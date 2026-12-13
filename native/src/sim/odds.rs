//! odds: the executor's combat answers (seat M, c10, 13 Dec). Pure and fast: plain structs in,
//! numbers out, no files, no tool, no allocation on the hot path beyond the caller's slices.
//! For the unit-control seat (every front segment every game hour) and the order invariants
//! ("an attack needs supply and odds", "a declaration needs every border held").
//!
//! The model is the hourly round of combat.rs (the 1.20.x reconstruction) collapsed to one
//! aggregate hour per side, then corrected by the factors MEASURED against recorded battles
//! (c10/model/VALIDATION-1.md, [`FIT`]); every answer carries its error band from the same
//! measurement. Nothing here names a country, a state or a date; constants come from the loaded
//! defines ([`Rules`]) or from the fit, never typed game numbers.
//!
//! - [`rates`]: organisation and strength each side loses per hour, with the 80% band;
//! - [`odds`]: who breaks first, when, and what it costs (the attack go/no-go);
//! - [`hold`]: the fewest of a template to hold a segment against what faces it at a confidence;
//! - [`break_in`]: the fewest of a template to break a segment within a time at a confidence;
//! - [`best_template`]: among the templates a country already has, the best for a role and width.
use super::combat::{Rules, Unit};

/// Conditions of one battle. Attack factors are summed per family as the game's tooltip shows
/// them and multiply the side's attack; unknown inputs stay at their neutral default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Conditions {
    /// battle width: terrain width + support width per extra direction
    pub width: f64,
    /// the terrain's attack modifier for the attacker (common/terrain units.attack, e.g. -0.25)
    pub terrain_attack: f64,
    /// the worst river crossing of the attackers (0, or the defines' -0.3 / -0.6)
    pub river: f64,
    /// fort level of the defender's province (BASE_FORT_PENALTY per level on the attacker)
    pub fort: f64,
    /// planning bonus per side [attacker, defender] (0..PLANNING_MAX and techs)
    pub planning: [f64; 2],
    /// supply ratio per side, 1 = full; below 1 the defines' COMBAT_SUPPLY_LACK_* apply by the
    /// missing share (measured scale: [`FIT`].supply_full_lack_at)
    pub supply: [f64; 2],
    /// any further attack factor per side the caller knows (general skill, night, weather,
    /// air superiority on defence, ...), as (1 + value)
    pub attack_extra: [f64; 2],
    /// any further defence factor per side (entrenchment, air superiority), as (1 + value)
    pub defence_extra: [f64; 2],
    /// whether a side's statistics are ESTIMATED from the files (an enemy: its history templates
    /// with the technologies of the year, FAIR) rather than read (our own divisions). When exactly
    /// one side is estimated, the measured correction [`FIT`].estimated_deals / _takes applies:
    /// estimated enemies hit harder and suffer less than their file statistics say.
    pub estimated: [bool; 2],
    /// the fort penalty per level (NMilitary.BASE_FORT_PENALTY)
    pub fort_per_level: f64,
    /// COMBAT_SUPPLY_LACK_ATTACKER_ATTACK, _ATTACKER_DEFEND, _DEFENDER_ATTACK, _DEFENDER_DEFEND
    pub supply_lack: [f64; 4],
}

impl Default for Conditions {
    fn default() -> Self {
        Conditions {
            width: 70.0,
            terrain_attack: 0.0,
            river: 0.0,
            fort: 0.0,
            planning: [0.0, 0.0],
            supply: [1.0, 1.0],
            attack_extra: [0.0, 0.0],
            defence_extra: [0.0, 0.0],
            estimated: [false, false],
            fort_per_level: -0.15,
            supply_lack: [-0.25, -0.65, -0.35, -0.15],
        }
    }
}

impl Conditions {
    /// The defines' values of the fort penalty and supply lack (the rest is per battle).
    pub fn with_defines(mut self, d: &super::defines::Defines) -> Self {
        if let Some(v) = d.num("NMilitary.BASE_FORT_PENALTY") {
            self.fort_per_level = v;
        }
        for (i, k) in [
            "NMilitary.COMBAT_SUPPLY_LACK_ATTACKER_ATTACK",
            "NMilitary.COMBAT_SUPPLY_LACK_ATTACKER_DEFEND",
            "NMilitary.COMBAT_SUPPLY_LACK_DEFENDER_ATTACK",
            "NMilitary.COMBAT_SUPPLY_LACK_DEFENDER_DEFEND",
        ]
        .iter()
        .enumerate()
        {
            if let Some(v) = d.num(k) {
                self.supply_lack[i] = v;
            }
        }
        self
    }

    fn lack(&self, side: usize) -> f64 {
        ((1.0 - self.supply[side]) / FIT.supply_full_lack_at).clamp(0.0, 1.0)
    }

    /// (attack factor, defence factor) of a side (0 attacker, 1 defender).
    pub fn factors(&self, side: usize) -> (f64, f64) {
        let l = self.lack(side);
        if side == 0 {
            let a = (1.0 + self.terrain_attack)
                * (1.0 + self.river)
                * (1.0 + self.fort_per_level * self.fort).max(0.0)
                * (1.0 + self.planning[0])
                * (1.0 + self.supply_lack[0] * l)
                * (1.0 + self.attack_extra[0]);
            let d = (1.0 + self.supply_lack[1] * l) * (1.0 + self.defence_extra[0]);
            (a.max(0.0), d.max(0.0))
        } else {
            let a = (1.0 + self.planning[1])
                * (1.0 + self.supply_lack[2] * l)
                * (1.0 + self.attack_extra[1]);
            let d = (1.0 + self.supply_lack[3] * l) * (1.0 + self.defence_extra[1]);
            (a.max(0.0), d.max(0.0))
        }
    }
}

/// The measured corrections and error of the aggregate model (VALIDATION-1, fitted on the
/// recorded battles of 26 runs of 1.20.1/1.20.2 with `validate.py fit`). Changing the model or a
/// fit changes [`MODEL`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    /// observed / modelled organisation damage, all else equal
    pub k_org: f64,
    /// observed / modelled strength damage (the division's shown strength)
    pub k_str: f64,
    /// the damage a side takes grows as (engaged divisions taking)^a beyond the model
    pub taker_exp: f64,
    /// ... and as (engaged divisions dealing)^b
    pub dealer_exp: f64,
    /// supply ratio at which the defines' full supply-lack penalty is reached
    pub supply_full_lack_at: f64,
    /// one standard deviation of ln(observed/predicted) of a side's hourly organisation loss
    pub sd_rate: f64,
    /// one standard deviation of ln(lasts_att / lasts_def) error over a whole battle (from the
    /// observed winner against the predicted ratio)
    pub sd_ratio: f64,
    /// observed battle length / predicted (sides give up before their last organisation point)
    pub k_hours: f64,
    /// one standard deviation of ln(observed / predicted) battle length
    pub sd_hours: f64,
    /// with one side estimated from files: the damage it deals x this, and takes x `estimated_takes`
    pub estimated_deals: f64,
    pub estimated_takes: f64,
}

/// The fit of VALIDATION-1 (see c10/model/VALIDATION-1.md section 6 for the numbers).
pub const FIT: Fit = Fit {
    k_org: 1.13,
    k_str: 1.09,
    taker_exp: 0.56,
    dealer_exp: -0.41,
    supply_full_lack_at: 0.5,
    sd_rate: 0.74,
    sd_ratio: 1.2,
    k_hours: 0.76,
    sd_hours: 0.6,
    estimated_deals: 1.43,
    estimated_takes: 0.81,
};

pub const MODEL: &str = "odds-1";

/// One side's hour against the other, aggregated: (organisation, strength) the `takers` lose per
/// hour from the `dealers`' line. `dealer_attack` and `taker_defence` are the side factors;
/// `takers_defend`: the takers are the defender (their defence is the pool, else breakthrough).
fn hour(
    rules: &Rules,
    dealers: &[Unit],
    takers: &[Unit],
    width: f64,
    dealer_attack: f64,
    taker_defence: f64,
    takers_defend: bool,
) -> (f64, f64, usize, usize) {
    let (dl, nd) = line(dealers, width);
    let (tl, nt) = line(takers, width);
    if nd == 0 || nt == 0 {
        return (0.0, 0.0, nd, nt);
    }
    // the takers' line, weighted by width: mean hardness, armour, piercing; the pool
    let (mut tw, mut hard, mut pool) = (0.0, 0.0, 0.0);
    for u in takers.iter().take(tl) {
        let w = u.width.max(1e-9);
        tw += w;
        hard += w * u.hardness;
        pool += 0.1
            * if takers_defend {
                u.defense
            } else {
                u.breakthrough
            };
    }
    hard /= tw;
    pool *= taker_defence;
    let (mut n, mut org_per_hit, mut str_per_hit) = (0.0, 0.0, 0.0);
    for u in dealers.iter().take(dl) {
        let a = 0.1 * (u.soft * (1.0 - hard) + u.hard * hard) * dealer_attack;
        // damage per hit of this dealer, averaged over the takers by width
        let (mut o, mut s) = (0.0, 0.0);
        for t in takers.iter().take(tl) {
            let w = t.width.max(1e-9) / tw;
            let aos = rules.unpierced(t.piercing, u.armor);
            let (od, sd) = if aos {
                (rules.org_dice_aos, rules.str_dice_aos)
            } else {
                (rules.org_dice, rules.str_dice)
            };
            let k = super::combat::strength_step(u) * rules.tier(u.piercing, t.armor);
            o += w * (od + 1.0) / 2.0 * rules.org_mod * k;
            s += w * (sd + 1.0) / 2.0 * rules.str_mod * k;
        }
        n += a;
        org_per_hit += a * o;
        str_per_hit += a * s;
    }
    if n <= 0.0 {
        return (0.0, 0.0, nd, nt);
    }
    let (org_per_hit, str_per_hit) = (org_per_hit / n, str_per_hit / n);
    let hits = rules.hit_def * n.min(pool) + rules.hit_no_def * (n - pool).max(0.0);
    (hits * org_per_hit, hits * str_per_hit, nd, nt)
}

/// How many units from the front fit the width (the first always does; the line may run over
/// by the defines' over-width rule as in combat.rs), and how many that is.
fn line(units: &[Unit], width: f64) -> (usize, usize) {
    let mut used = 0.0;
    let mut k = 0;
    for u in units {
        if u.org <= 1e-9 || u.strength <= 1e-9 {
            break;
        }
        if k > 0 && used + u.width > width * 1.33 {
            break;
        }
        used += u.width;
        k += 1;
        if used >= width {
            break;
        }
    }
    (k, k)
}

/// Per-hour losses with their band.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rates {
    /// organisation lost per hour by [attacker, defender] (sum over the side's engaged divisions)
    pub org: [f64; 2],
    /// strength (HP) lost per hour
    pub str: [f64; 2],
    /// 80% band of `org` (the measured error)
    pub org_band: [(f64, f64); 2],
    /// engaged divisions [attacker, defender]
    pub engaged: [usize; 2],
}

/// z of the 80% two-sided band.
const Z80: f64 = 1.2816;

/// What each side loses per hour with the attacker's `att` against the defender's `def` (units in
/// line order, engaged first), corrected by [`FIT`].
pub fn rates(rules: &Rules, att: &[Unit], def: &[Unit], c: &Conditions) -> Rates {
    let (aa, ad) = c.factors(0);
    let (da, dd) = c.factors(1);
    // damage the defender takes from the attacker (pool = defender's defence), and back
    let (od, sd, na, nd) = hour(rules, att, def, c.width, aa, dd, true);
    let (oa, sa, nd2, na2) = hour(rules, def, att, c.width, da, ad, false);
    let _ = (nd2, na2);
    let f = |taker: usize, dealer: usize| {
        (taker.max(1) as f64).powf(FIT.taker_exp) * (dealer.max(1) as f64).powf(FIT.dealer_exp)
    };
    let mut org = [FIT.k_org * oa * f(na, nd), FIT.k_org * od * f(nd, na)];
    if c.estimated[0] != c.estimated[1] {
        // damage TAKEN by side e: the estimated side takes less, the read side more
        let e = if c.estimated[0] { 0 } else { 1 };
        org[e] *= FIT.estimated_takes;
        org[1 - e] *= FIT.estimated_deals;
    }
    let band = |x: f64| {
        (
            (x * (-Z80 * FIT.sd_rate).exp()),
            (x * (Z80 * FIT.sd_rate).exp()),
        )
    };
    let mut st = [FIT.k_str * sa * f(na, nd), FIT.k_str * sd * f(nd, na)];
    if c.estimated[0] != c.estimated[1] {
        let e = if c.estimated[0] { 0 } else { 1 };
        st[e] *= FIT.estimated_takes;
        st[1 - e] *= FIT.estimated_deals;
    }
    Rates {
        org,
        str: st,
        org_band: [band(org[0]), band(org[1])],
        engaged: [na, nd],
    }
}

/// The attack go/no-go.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Odds {
    /// probability that the defender breaks first and within `horizon` hours
    pub p_win: f64,
    /// expected hours until the first side breaks (organisation of all its divisions gone)
    pub hours: f64,
    /// 80% band of `hours`
    pub hours_band: (f64, f64),
    /// hours each side lasts at the expected rates [attacker, defender]
    pub lasts: [f64; 2],
    /// lasts[attacker] / lasts[defender]: above 1 the defender breaks first; with its 80% band.
    /// The owner's risk rule (CONSULTATION-1213 item 33): an operation whose failure would lose
    /// the campaign starts only when the LOW end of this band is above 1 (equivalently
    /// p_win >= 0.9); tempo operations use the expectation (p_win >= 0.5).
    pub ratio: f64,
    pub ratio_band: (f64, f64),
    /// strength (HP) each side loses until `hours`, expected
    pub hp_lost: [f64; 2],
    pub rates: Rates,
}

fn phi(x: f64) -> f64 {
    // Abramowitz-Stegun 7.1.26 on erf: |error| < 1.5e-7
    let t = 1.0 / (1.0 + 0.327_591_1 * x.abs() / std::f64::consts::SQRT_2);
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-(x * x) / 2.0).exp();
    if x >= 0.0 {
        0.5 * (1.0 + y)
    } else {
        0.5 * (1.0 - y)
    }
}

fn org_of(units: &[Unit]) -> f64 {
    units.iter().map(|u| u.org.max(0.0)).sum()
}

/// Who breaks first, when, at what cost: a side lasts (its organisation, reserves included) /
/// (its hourly loss); the ratio of the two lasts carries the measured error [`FIT`].sd_ratio.
pub fn odds(rules: &Rules, att: &[Unit], def: &[Unit], c: &Conditions, horizon: f64) -> Odds {
    let r = rates(rules, att, def, c);
    let last = |o: f64, rate: f64| if rate > 1e-9 { o / rate } else { f64::INFINITY };
    let lasts = [
        last(org_of(att), r.org[0]) * FIT.k_hours,
        last(org_of(def), r.org[1]) * FIT.k_hours,
    ];
    let hours = lasts[0].min(lasts[1]);
    // P(defender breaks first) = P(ln lasts_d < ln lasts_a) with the measured spread
    let mu = if lasts[1].is_finite() && lasts[0].is_finite() {
        (lasts[0] / lasts[1]).ln()
    } else if lasts[1].is_finite() {
        10.0
    } else {
        -10.0
    };
    let first = phi(mu / FIT.sd_ratio);
    // and within the horizon: P(lasts_d < horizon) with the rate's own spread
    let in_time = if lasts[1].is_finite() && horizon.is_finite() {
        phi((horizon / lasts[1]).ln() / FIT.sd_hours)
    } else if horizon.is_finite() {
        0.0
    } else {
        1.0
    };
    let band = (
        hours * (-Z80 * FIT.sd_hours).exp(),
        hours * (Z80 * FIT.sd_hours).exp(),
    );
    let h = if hours.is_finite() { hours } else { horizon };
    let ratio = mu.exp();
    Odds {
        p_win: first * in_time,
        hours,
        hours_band: band,
        lasts,
        ratio,
        ratio_band: (
            (mu - Z80 * FIT.sd_ratio).exp(),
            (mu + Z80 * FIT.sd_ratio).exp(),
        ),
        hp_lost: [r.str[0] * h, r.str[1] * h],
        rates: r,
    }
}

/// The fewest divisions of `ours` (as the defender) for which the enemy's attack `enemy` breaks
/// us within `horizon` hours with probability at most 1 - `confidence`; None above `max_n`.
pub fn hold(
    rules: &Rules,
    enemy: &[Unit],
    ours: &Unit,
    c: &Conditions,
    confidence: f64,
    horizon: f64,
    max_n: usize,
) -> Option<usize> {
    let mut side: Vec<Unit> = Vec::with_capacity(max_n);
    for n in 1..=max_n {
        side.push(ours.clone());
        let o = odds(rules, enemy, &side, c, horizon);
        if o.p_win <= 1.0 - confidence {
            return Some(n);
        }
    }
    None
}

/// The fewest divisions of `ours` (as the attacker) that break `enemy` within `within` hours with
/// probability at least `confidence`; None above `max_n`.
pub fn break_in(
    rules: &Rules,
    enemy: &[Unit],
    ours: &Unit,
    c: &Conditions,
    within: f64,
    confidence: f64,
    max_n: usize,
) -> Option<usize> {
    let mut side: Vec<Unit> = Vec::with_capacity(max_n);
    for n in 1..=max_n {
        side.push(ours.clone());
        if odds(rules, &side, enemy, c, within).p_win >= confidence {
            return Some(n);
        }
    }
    None
}

/// The role a template is judged for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Attack,
    Defend,
}

/// One template's score in [`best_template`].
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub name: String,
    /// divisions that fill the width
    pub n: usize,
    /// attack: P(win within the horizon); defend: 1 - P(the enemy wins within it)
    pub p: f64,
    /// the exchange: (enemy organisation share lost per hour) / (ours)
    pub exchange: f64,
    /// IC of the divisions that fill the width
    pub ic: f64,
}

/// Among `templates` (name, statistics at full strength, IC per division), the best for `role`
/// against `enemy` on a battle of `c.width`: each fills the width with as many divisions as fit,
/// sorted by the chance, then the exchange per IC.
pub fn best_template(
    rules: &Rules,
    templates: &[(String, Unit, f64)],
    enemy: &[Unit],
    c: &Conditions,
    role: Role,
    horizon: f64,
) -> Vec<Choice> {
    let mut out = Vec::new();
    for (name, u, ic) in templates {
        if u.width <= 0.0 {
            continue;
        }
        let n = ((c.width / u.width).floor() as usize).max(1);
        let side: Vec<Unit> = vec![u.clone(); n];
        let (o, mine) = match role {
            Role::Attack => (odds(rules, &side, enemy, c, horizon), 0),
            Role::Defend => (odds(rules, enemy, &side, c, horizon), 1),
        };
        let share = |units: &[Unit], rate: f64| {
            let m: f64 = units.iter().map(|u| u.org_max).sum();
            if m > 0.0 {
                rate / m
            } else {
                0.0
            }
        };
        let (them, us) = if mine == 0 {
            (share(enemy, o.rates.org[1]), share(&side, o.rates.org[0]))
        } else {
            (share(enemy, o.rates.org[0]), share(&side, o.rates.org[1]))
        };
        out.push(Choice {
            name: name.clone(),
            n,
            p: if mine == 0 { o.p_win } else { 1.0 - o.p_win },
            exchange: if us > 0.0 { them / us } else { f64::INFINITY },
            ic: ic * n as f64,
        });
    }
    out.sort_by(|a, b| {
        b.p.partial_cmp(&a.p)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                (b.exchange / b.ic.max(1.0))
                    .partial_cmp(&(a.exchange / a.ic.max(1.0)))
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::defines::Defines;
    use serde_json::Value;

    /// The 1.20.2 defines the round reads (the same numbers the files give; tests carry no game).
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
        let d = Defines::read([("common/defines/00_defines.lua", text)].into_iter());
        Rules::from_defines(&d).expect("rules")
    }

    fn inf(org: f64) -> Unit {
        Unit {
            name: "line".into(),
            soft: 110.0,
            hard: 16.0,
            defense: 315.0,
            breakthrough: 48.0,
            armor: 0.0,
            piercing: 6.0,
            hardness: 0.0,
            width: 18.0,
            hp: 227.0,
            org_max: 50.0,
            strength: 227.0,
            org,
        }
    }

    fn unit(v: &Value) -> Unit {
        crate::sim::observe::unit_of(v)
    }

    fn side(v: &Value) -> Vec<Unit> {
        v["units"].as_array().unwrap().iter().map(unit).collect()
    }

    fn engaged(v: &Value) -> Vec<Unit> {
        let j: Vec<u64> = v["join_hour"]
            .as_array()
            .map(|a| a.iter().map(|x| x.as_u64().unwrap_or(0)).collect())
            .unwrap_or_default();
        side(v)
            .into_iter()
            .enumerate()
            .filter(|(i, _)| j.get(*i).copied().unwrap_or(0) == 0)
            .map(|(_, u)| u)
            .collect()
    }

    fn cond(c: &Value) -> Conditions {
        let f = |s: &str, k: &str| c[s][k].as_f64().unwrap_or(1.0) - 1.0;
        Conditions {
            width: c["width"].as_f64().unwrap(),
            attack_extra: [f("attacker", "attack_mult"), f("defender", "attack_mult")],
            defence_extra: [f("attacker", "defence_mult"), f("defender", "defence_mult")],
            estimated: [
                c["estimated"][0].as_bool().unwrap_or(false),
                c["estimated"][1].as_bool().unwrap_or(false),
            ],
            ..Default::default()
        }
    }

    fn observed() -> Vec<Value> {
        include_str!("testdata/odds_observed.jsonl")
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn equal_sides_are_even_and_numbers_help_the_attacker() {
        let r = rules();
        let c = Conditions::default();
        let one = odds(&r, &[inf(50.0)], &[inf(50.0)], &c, f64::INFINITY);
        assert!(
            one.p_win < 0.5,
            "the defender's defence pool is larger than the attacker's breakthrough: {one:?}"
        );
        let three = odds(&r, &vec![inf(50.0); 3], &[inf(50.0)], &c, f64::INFINITY);
        assert!(three.p_win > one.p_win, "{three:?} vs {one:?}");
        let fort = odds(
            &r,
            &vec![inf(50.0); 3],
            &[inf(50.0)],
            &Conditions { fort: 3.0, ..c },
            f64::INFINITY,
        );
        assert!(fort.p_win < three.p_win);
        let river = odds(
            &r,
            &vec![inf(50.0); 3],
            &[inf(50.0)],
            &Conditions { river: -0.6, ..c },
            f64::INFINITY,
        );
        assert!(river.p_win < three.p_win);
        let low = odds(
            &r,
            &vec![inf(50.0); 3],
            &[inf(50.0)],
            &Conditions {
                supply: [0.3, 1.0],
                ..c
            },
            f64::INFINITY,
        );
        assert!(low.p_win < three.p_win);
        assert!(one.ratio_band.0 < one.ratio && one.ratio < one.ratio_band.1);
        assert!(one.hours_band.0 < one.hours && one.hours < one.hours_band.1);
    }

    #[test]
    fn sizing_grows_with_confidence_and_is_none_when_out_of_reach() {
        let r = rules();
        let c = Conditions::default();
        let enemy = vec![inf(50.0); 2];
        let h70 = hold(&r, &enemy, &inf(50.0), &c, 0.7, 72.0, 12).expect("hold 70%");
        let h95 = hold(&r, &enemy, &inf(50.0), &c, 0.95, 72.0, 12).expect("hold 95%");
        assert!(h95 >= h70, "{h95} {h70}");
        let b50 = break_in(&r, &enemy, &inf(50.0), &c, 96.0, 0.5, 24);
        let b90 = break_in(&r, &enemy, &inf(50.0), &c, 96.0, 0.9, 24);
        if let (Some(a), Some(b)) = (b50, b90) {
            assert!(b >= a);
        }
        assert_eq!(
            break_in(
                &r,
                &enemy,
                &inf(50.0),
                &Conditions { fort: 10.0, ..c },
                24.0,
                0.99,
                3
            ),
            None
        );
    }

    #[test]
    fn best_template_prefers_the_stronger_layout_at_equal_cost() {
        let r = rules();
        let mut strong = inf(50.0);
        strong.soft = 160.0;
        strong.breakthrough = 80.0;
        let ts = vec![
            ("weak".to_string(), inf(50.0), 600.0),
            ("strong".to_string(), strong, 600.0),
        ];
        let out = best_template(
            &r,
            &ts,
            &[inf(50.0)],
            &Conditions::default(),
            Role::Attack,
            120.0,
        );
        assert_eq!(out[0].name, "strong");
    }

    /// OBSERVATION test (VALIDATION-1): recorded intervals of real battles (1.20.1/1.20.2, exact
    /// statistics on both sides). The observed hourly organisation loss of a side lies inside the
    /// 80% band of `rates` for 60-95% of them (a calibrated band holds about 80%).
    #[test]
    fn recorded_intervals_fall_in_the_band() {
        let r = rules();
        let (mut inside, mut n) = (0, 0);
        for o in observed().iter().filter(|o| o["kind"] == "interval") {
            let h = o["hours"].as_f64().unwrap();
            let rt = rates(
                &r,
                &engaged(&o["attacker"]),
                &engaged(&o["defender"]),
                &cond(o),
            );
            for s in 0..2 {
                let obs = o["org_lost"][s].as_f64().unwrap() / h;
                if obs + rt.org[s] < 0.02 {
                    continue;
                }
                n += 1;
                let (lo, hi) = rt.org_band[s];
                if obs >= lo - 0.01 && obs <= hi + 0.01 {
                    inside += 1;
                }
            }
        }
        let share = inside as f64 / n as f64;
        eprintln!("observed inside the 80% band: {inside} of {n}");
        assert!(n >= 100, "{n}");
        assert!(
            (0.6..=0.95).contains(&share),
            "{inside} of {n} inside the 80% band"
        );
    }

    /// OBSERVATION test: whole recorded battles; the predicted winner is right at least as often
    /// as "the defender always holds" (the base rate of the sample) and in at least 70%.
    #[test]
    fn recorded_battles_winner() {
        let r = rules();
        let (mut right, mut defender, mut n) = (0, 0, 0);
        for o in observed().iter().filter(|o| o["kind"] == "whole") {
            let od = odds(
                &r,
                &side(&o["attacker"]),
                &side(&o["defender"]),
                &cond(o),
                f64::INFINITY,
            );
            let w = o["winner"].as_u64().unwrap();
            n += 1;
            defender += (w == 1) as usize;
            right += ((od.p_win >= 0.5) == (w == 0)) as usize;
        }
        assert!(n >= 40);
        eprintln!("winner right {right} of {n}; defender won {defender}");
        assert!(
            right >= defender && right * 10 >= n * 7,
            "{right} right of {n}; defender won {defender}"
        );
    }

    /// Seat U evaluates every front segment every game hour: one answer for 24 against 24 must
    /// cost microseconds (release); the debug bound only catches an accidental blow-up.
    #[test]
    fn fast() {
        let r = rules();
        let a = vec![inf(50.0); 24];
        let d = vec![inf(50.0); 24];
        let c = Conditions {
            width: 160.0,
            ..Default::default()
        };
        let t = std::time::Instant::now();
        let mut s = 0.0;
        for _ in 0..1000 {
            s += odds(&r, &a, &d, &c, 96.0).p_win;
        }
        let per = t.elapsed().as_secs_f64() / 1000.0;
        assert!(s.is_finite());
        let bound = if cfg!(debug_assertions) {
            500e-6
        } else {
            20e-6
        };
        assert!(per < bound, "{:.1} us per odds", per * 1e6);
        eprintln!("odds 24v24: {:.2} us", per * 1e6);
    }
}
