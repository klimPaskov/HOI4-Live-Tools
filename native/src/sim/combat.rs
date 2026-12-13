//! The hourly land-combat round in EXPECTED-VALUE mode (DESIGN build step 3; SPEC-LAND-COMBAT
//! G3/G4; research 251's reconstruction RE-FIRST-TARGET section 2, labelled `reconstructed_re`).
//! Pure: plain structs in, plain numbers out; every constant comes from the loaded defines
//! (`Rules::from_defines`), a missing one is named, never replaced.
//!
//! One hour, both sides attack (applied at the hour's end: switch `order = simultaneous`; RE left
//! the side order open):
//! 1. split: each line division sends DAMAGE_SPLIT_ON_FIRST_TARGET of its attack to its best
//!    target (RE 2.2 score) and the rest over the enemy line by width;
//! 2. attacks n = mult x share x 0.1 x (soft x (1 - hardness_t) + hard x hardness_t);
//! 3. the target's defence (defence against the attacker side, breakthrough against the defender
//!    side) x 0.1 x its multiplier is ONE pool per target and hour shared by all its attackers:
//!    hits = (1 - BASE_CHANCE_TO_AVOID_HIT) x min(N, D) + (1 - CHANCE_TO_AVOID_HIT_AT_NO_DEF) x
//!    max(0, N - D), shared by the attackers in proportion to their attacks;
//! 4. damage per hit = mean die (1..k) x LAND_COMBAT_*_DAMAGE_MODIFIER x the attacker's strength
//!    step (max 0.1, floor(10 x strength share) / 10) x the piercing tier of the attacker against
//!    the target; the ARMOR_ON_SOFT dice REPLACE the normal ones when the target cannot pierce the
//!    attacker's armour;
//! 5. a division at organisation 0 (or strength 0) leaves the line; reserves fill the width at once
//!    (switch `reinforce = immediate`; the game's REINFORCE_CHANCE draw is step 4's).
//!
//! Width: a division joins the line while the line is narrower than the battle and joining keeps
//! the over-width penalty (COMBAT_OVER_WIDTH_PENALTY per share over) at or above
//! COMBAT_OVER_WIDTH_PENALTY_MAX; the first always joins. Stacking: COMBAT_STACKING_PENALTY per
//! division of the side above COMBAT_STACKING_START + COMBAT_STACKING_EXTRA per extra direction.
//! Both multiply attack and defence (switch; E5 settles it).
use super::defines::Defines;

/// The constants of the round, read from the defines.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    pub org_dice: f64,
    pub str_dice: f64,
    pub org_dice_aos: f64,
    pub str_dice_aos: f64,
    pub org_mod: f64,
    pub str_mod: f64,
    /// hit chance with defence left and without (1 - avoid / 100)
    pub hit_def: f64,
    pub hit_no_def: f64,
    pub thresholds: Vec<f64>,
    pub values: Vec<f64>,
    pub split_first: f64,
    pub soft_targeting: f64,
    pub hard_targeting: f64,
    pub min_hours: f64,
    pub over_width: f64,
    pub over_width_max: f64,
    pub stack_start: f64,
    pub stack_extra: f64,
    pub stack_penalty: f64,
    pub equipment_loss: f64,
}

pub const KEYS: [&str; 20] = [
    "NMilitary.LAND_COMBAT_ORG_DICE_SIZE",
    "NMilitary.LAND_COMBAT_STR_DICE_SIZE",
    "NMilitary.LAND_COMBAT_ORG_ARMOR_ON_SOFT_DICE_SIZE",
    "NMilitary.LAND_COMBAT_STR_ARMOR_ON_SOFT_DICE_SIZE",
    "NMilitary.LAND_COMBAT_ORG_DAMAGE_MODIFIER",
    "NMilitary.LAND_COMBAT_STR_DAMAGE_MODIFIER",
    "NMilitary.BASE_CHANCE_TO_AVOID_HIT",
    "NMilitary.CHANCE_TO_AVOID_HIT_AT_NO_DEF",
    "NMilitary.PIERCING_THRESHOLDS",
    "NMilitary.PIERCING_THRESHOLD_DAMAGE_VALUES",
    "NMilitary.DAMAGE_SPLIT_ON_FIRST_TARGET",
    "NMilitary.SOFT_ATTACK_TARGETING_FACTOR",
    "NMilitary.HARD_ATTACK_TARGETING_FACTOR",
    "NMilitary.COMBAT_MINIMUM_TIME",
    "NMilitary.COMBAT_OVER_WIDTH_PENALTY",
    "NMilitary.COMBAT_OVER_WIDTH_PENALTY_MAX",
    "NMilitary.COMBAT_STACKING_START",
    "NMilitary.COMBAT_STACKING_EXTRA",
    "NMilitary.COMBAT_STACKING_PENALTY",
    "NMilitary.EQUIPMENT_COMBAT_LOSS_FACTOR",
];

impl Rules {
    /// The rules of the loaded defines, or the names of the defines they lack.
    pub fn from_defines(d: &Defines) -> Result<Rules, Vec<&'static str>> {
        let missing: Vec<&'static str> = KEYS
            .iter()
            .copied()
            .filter(|k| {
                if k.ends_with("THRESHOLDS") || k.ends_with("DAMAGE_VALUES") {
                    d.nums(k).is_none_or(|v| v.is_empty())
                } else {
                    d.num(k).is_none()
                }
            })
            .collect();
        if !missing.is_empty() {
            return Err(missing);
        }
        let n = |i: usize| d.num(KEYS[i]).unwrap_or(f64::NAN);
        Ok(Rules {
            org_dice: n(0),
            str_dice: n(1),
            org_dice_aos: n(2),
            str_dice_aos: n(3),
            org_mod: n(4),
            str_mod: n(5),
            hit_def: 1.0 - n(6) / 100.0,
            hit_no_def: 1.0 - n(7) / 100.0,
            thresholds: d.nums(KEYS[8]).unwrap_or_default(),
            values: d.nums(KEYS[9]).unwrap_or_default(),
            split_first: n(10),
            soft_targeting: n(11),
            hard_targeting: n(12),
            min_hours: n(13),
            over_width: n(14),
            over_width_max: n(15),
            stack_start: n(16),
            stack_extra: n(17),
            stack_penalty: n(18),
            equipment_loss: n(19),
        })
    }

    pub fn tier(&self, piercing: f64, armour: f64) -> f64 {
        super::division::pierce_tier(piercing, armour, &self.thresholds, &self.values)
    }

    /// Whether `piercing` falls short of `armour` (the armour class above the first threshold).
    pub fn unpierced(&self, piercing: f64, armour: f64) -> bool {
        armour > 0.0 && piercing / armour < self.thresholds.first().copied().unwrap_or(1.0)
    }
}

/// One division in the battle: its locked statistics and its state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Unit {
    pub name: String,
    pub soft: f64,
    pub hard: f64,
    pub defense: f64,
    pub breakthrough: f64,
    pub armor: f64,
    pub piercing: f64,
    pub hardness: f64,
    pub width: f64,
    pub hp: f64,
    pub org_max: f64,
    pub strength: f64,
    pub org: f64,
}

/// One side: its divisions in order (the line fills from the front) and the modifiers not
/// computed here, as factors on attack and on defence/breakthrough (terrain, river, fort,
/// planning, given multipliers; each named by the caller).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    pub units: Vec<Unit>,
    pub attack_mult: f64,
    pub defence_mult: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    /// the battle width: terrain width + support width per extra direction
    pub width: f64,
    pub directions: usize,
    pub hours: usize,
}

/// One hour's damage TAKEN by each side ([attacker, defender]), as hoi4_battles counts it, and
/// the expected variance of that hour's damage (hits and dice; for the 95% band).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hour {
    pub org_taken: [f64; 2],
    pub str_taken: [f64; 2],
    pub org_var: [f64; 2],
    pub str_var: [f64; 2],
    pub line: [usize; 2],
    pub line_width: [f64; 2],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub hours: Vec<Hour>,
    /// 0 attacker, 1 defender; None when no side is out within the horizon
    pub winner: Option<usize>,
    pub end_hour: Option<usize>,
    pub units: [Vec<Unit>; 2],
}

/// The strength step of the damage a division deals (RE 2.5): max(0.1, floor(10 x share) / 10).
pub fn strength_step(u: &Unit) -> f64 {
    if u.hp <= 0.0 {
        return 1.0;
    }
    ((10.0 * u.strength / u.hp + 1e-9).floor() / 10.0).max(0.1)
}

fn fighting(u: &Unit) -> bool {
    u.org > 1e-9 && u.strength > 1e-9
}

/// The line of a side: the divisions in it keep their places; the next fighting ones join while
/// the line is narrower than the battle and the over-width penalty stays at or above its cap.
fn fill(
    line: &mut Vec<usize>,
    units: &[Unit],
    rules: &Rules,
    width: f64,
    join: &[usize],
    hour: usize,
) {
    line.retain(|i| fighting(&units[*i]));
    for (i, u) in units.iter().enumerate() {
        if line.contains(&i) || !fighting(u) || join.get(i).is_some_and(|h| *h > hour) {
            continue;
        }
        let used: f64 = line.iter().map(|j| units[*j].width).sum();
        if !line.is_empty() && used >= width {
            break;
        }
        let over = ((used + u.width - width) / width).max(0.0);
        if line.is_empty() || rules.over_width * over >= rules.over_width_max - 1e-9 {
            line.push(i);
        }
    }
}

/// The side's factor from over-width and stacking.
fn width_factor(line: &[usize], units: &[Unit], rules: &Rules, setup: &Setup) -> f64 {
    let used: f64 = line.iter().map(|j| units[*j].width).sum();
    let over = ((used - setup.width) / setup.width).max(0.0);
    let ow = (1.0 + (rules.over_width * over).max(rules.over_width_max)).max(0.0);
    let n = units.iter().filter(|u| fighting(u)).count() as f64;
    let free = rules.stack_start + rules.stack_extra * (setup.directions.max(1) as f64 - 1.0);
    let st = (1.0 + rules.stack_penalty * (n - free).max(0.0)).max(0.0);
    ow * st
}

/// Damage one side deals to the other in one hour: (org, strength, org variance, strength
/// variance) per target unit index.
#[allow(clippy::type_complexity)]
#[allow(clippy::too_many_arguments)] // one hour of one side: every input is a separate piece of state
fn side_hour(
    rules: &Rules,
    me: &[Unit],
    my_line: &[usize],
    my_mult: f64,
    them: &[Unit],
    their_line: &[usize],
    their_def_mult: f64,
    i_attack: bool,
) -> Vec<(usize, f64, f64, f64, f64)> {
    let mut out = Vec::new();
    if their_line.is_empty() {
        return out;
    }
    let total_w: f64 = their_line.iter().map(|t| them[*t].width.max(1e-9)).sum();
    // attacks per (attacker, target)
    let mut n = vec![vec![0.0f64; their_line.len()]; my_line.len()];
    for (ai, a) in my_line.iter().enumerate() {
        let u = &me[*a];
        let score = |t: &Unit| {
            (0.1 * u.hard * t.hardness * rules.hard_targeting
                + 0.1 * u.soft * (1.0 - t.hardness) * rules.soft_targeting)
                * if u.piercing < t.armor { 0.5 } else { 1.0 }
                * (1.0
                    - if t.org_max > 0.0 {
                        t.org / t.org_max
                    } else {
                        0.0
                    } / 4.0)
        };
        let mut best = 0;
        for (k, t) in their_line.iter().enumerate() {
            if score(&them[*t]) > score(&them[their_line[best]]) + 1e-12 {
                best = k;
            }
        }
        let f = rules.split_first.min(0.9);
        for (k, t) in their_line.iter().enumerate() {
            let tu = &them[*t];
            let share = (1.0 - f) * tu.width.max(1e-9) / total_w + if k == best { f } else { 0.0 };
            let a_raw = 0.1 * (u.soft * (1.0 - tu.hardness) + u.hard * tu.hardness);
            n[ai][k] = my_mult * share * a_raw;
        }
    }
    let mean = |k: f64| (k + 1.0) / 2.0;
    let var = |k: f64| (k * k - 1.0) / 12.0;
    for (k, t) in their_line.iter().enumerate() {
        let tu = &them[*t];
        let big_n: f64 = (0..my_line.len()).map(|ai| n[ai][k]).sum();
        if big_n <= 0.0 {
            continue;
        }
        let pool =
            0.1 * if i_attack {
                tu.defense
            } else {
                tu.breakthrough
            } * their_def_mult;
        let in_pool = big_n.min(pool.max(0.0));
        let past = (big_n - in_pool).max(0.0);
        let hits = rules.hit_def * in_pool + rules.hit_no_def * past;
        let hit_var = in_pool * rules.hit_def * (1.0 - rules.hit_def)
            + past * rules.hit_no_def * (1.0 - rules.hit_no_def);
        let (mut org, mut st, mut ov, mut sv) = (0.0, 0.0, 0.0, 0.0);
        for (ai, a) in my_line.iter().enumerate() {
            let share = n[ai][k] / big_n;
            if share <= 0.0 {
                continue;
            }
            let u = &me[*a];
            let (h, hv) = (hits * share, hit_var * share);
            let aos = rules.unpierced(tu.piercing, u.armor);
            let (od, sd) = if aos {
                (rules.org_dice_aos, rules.str_dice_aos)
            } else {
                (rules.org_dice, rules.str_dice)
            };
            let k_scale = strength_step(u) * rules.tier(u.piercing, tu.armor);
            let (ko, ks) = (k_scale * rules.org_mod, k_scale * rules.str_mod);
            org += h * mean(od) * ko;
            st += h * mean(sd) * ks;
            // compound sum: E[H] Var[X] + Var[H] E[X]^2
            ov += h * var(od) * ko * ko + hv * (mean(od) * ko).powi(2);
            sv += h * var(sd) * ks * ks + hv * (mean(sd) * ks).powi(2);
        }
        out.push((*t, org, st, ov, sv));
    }
    out
}

/// The battle hour by hour in expected values.
/// One hit row of an hour: (target, then the four damage numbers the hour sums).
type Hit = (usize, f64, f64, f64, f64);

/// One hour-by-hour battle, every unit in line from the start.
pub fn run(rules: &Rules, setup: &Setup, attacker: &Side, defender: &Side) -> Outcome {
    run_joined(rules, setup, attacker, defender, [&[], &[]])
}

/// [`run`] with the first hour each unit may enter the line (per side, index = unit; missing = 0,
/// at once). Observed battles: the game's reserves join by NMilitary.REINFORCE_CHANCE per hour,
/// not at once (c10/model VALIDATION-1).
#[allow(clippy::needless_range_loop)]
pub fn run_joined(
    rules: &Rules,
    setup: &Setup,
    attacker: &Side,
    defender: &Side,
    joins: [&[usize]; 2],
) -> Outcome {
    let mut units = [attacker.units.clone(), defender.units.clone()];
    let mults = [
        (attacker.attack_mult, attacker.defence_mult),
        (defender.attack_mult, defender.defence_mult),
    ];
    let mut lines: [Vec<usize>; 2] = [Vec::new(), Vec::new()];
    let mut out = Outcome::default();
    for hour in 0..setup.hours {
        for s in 0..2 {
            fill(&mut lines[s], &units[s], rules, setup.width, joins[s], hour);
        }
        let wf = [
            width_factor(&lines[0], &units[0], rules, setup),
            width_factor(&lines[1], &units[1], rules, setup),
        ];
        // a side with nothing left to fight: the battle is over
        let out_of = |s: usize, u: &[Vec<Unit>; 2]| !u[s].iter().any(fighting);
        if hour as f64 >= rules.min_hours && (out_of(0, &units) || out_of(1, &units)) {
            out.winner = Some(if out_of(0, &units) { 1 } else { 0 });
            out.end_hour = Some(hour);
            break;
        }
        let mut h = Hour {
            line: [lines[0].len(), lines[1].len()],
            line_width: [
                lines[0].iter().map(|i| units[0][*i].width).sum(),
                lines[1].iter().map(|i| units[1][*i].width).sum(),
            ],
            ..Default::default()
        };
        let mut dmg: [Vec<Hit>; 2] = [Vec::new(), Vec::new()];
        for s in 0..2 {
            let o = 1 - s;
            dmg[o] = side_hour(
                rules,
                &units[s],
                &lines[s],
                mults[s].0 * wf[s],
                &units[o],
                &lines[o],
                mults[o].1 * wf[o],
                s == 0,
            );
        }
        for (o, d) in dmg.iter().enumerate() {
            for (t, org, st, ov, sv) in d {
                let u = &mut units[o][*t];
                let (org, st) = (org.min(u.org), st.min(u.strength));
                u.org -= org;
                u.strength -= st;
                h.org_taken[o] += org;
                h.str_taken[o] += st;
                h.org_var[o] += ov;
                h.str_var[o] += sv;
            }
        }
        out.hours.push(h);
        if hour + 1 == setup.hours {
            break;
        }
    }
    // the end test once more after the last hour
    if out.winner.is_none() && out.hours.len() as f64 >= rules.min_hours {
        for s in 0..2 {
            if !units[s].iter().any(fighting) {
                out.winner = Some(1 - s);
                out.end_hour = Some(out.hours.len());
            }
        }
    }
    out.units = units;
    out
}
