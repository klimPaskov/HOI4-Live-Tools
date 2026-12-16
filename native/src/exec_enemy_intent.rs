//! Piece 2: what the enemy is about to do, with a probability, a horizon and the evidence.
//!
//! Each intent is a logistic score over named evidence: p = sigmoid(bias + sum(weight x value)). The
//! weights are priors stated here with their reason; the learner's calibration (Platt scaling per kind,
//! fitted on resolved predictions of earlier runs) turns `p_raw` into `p`. Every factor is kept in
//! `evidence` with its value and its contribution, so the commander's log and the narrator can say why.
//!
//! Only what a player sees: seen divisions and their trend, own coverage, battles the enemy started,
//! air power per region, sea dominance per region, public relations, world tension, the opponent's AI
//! script (the install's files, read as the game loads them) and what earlier runs taught.

use super::learn::Learner;
use super::{EnemyForce, Hour, Memory, Params, SegmentForce, StateId, Tag, View};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IntentKind {
    /// an attack on one land segment
    Attack,
    /// an enemy offensive through a neutral country's land
    ThroughNeutral,
    /// a naval invasion against an own coast
    NavalInvasion,
    /// a country at peace declares war on the player
    Declare,
    /// a country joins a war already running against the player
    Join,
    /// a counter-attack into an own advance (a salient in the enemy's former land)
    CounterAttack,
    /// the enemy's front breaks: retreat or collapse
    Collapse,
    /// a capitulation (the enemy's, or the player's own)
    Capitulation,
}

pub const KINDS: [IntentKind; 8] = [
    IntentKind::Attack,
    IntentKind::ThroughNeutral,
    IntentKind::NavalInvasion,
    IntentKind::Declare,
    IntentKind::Join,
    IntentKind::CounterAttack,
    IntentKind::Collapse,
    IntentKind::Capitulation,
];

impl IntentKind {
    pub fn name(self) -> &'static str {
        match self {
            IntentKind::Attack => "attack",
            IntentKind::ThroughNeutral => "through_neutral",
            IntentKind::NavalInvasion => "naval_invasion",
            IntentKind::Declare => "declare",
            IntentKind::Join => "join",
            IntentKind::CounterAttack => "counter_attack",
            IntentKind::Collapse => "collapse",
            IntentKind::Capitulation => "capitulation",
        }
    }
    pub fn from_name(s: &str) -> Option<IntentKind> {
        KINDS.iter().copied().find(|k| k.name() == s)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Evidence {
    pub fact: String,
    pub value: f64,
    /// the factor's contribution to the logit (weight x value)
    pub weight: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Intent {
    pub id: String,
    pub kind: IntentKind,
    pub actor: Tag,
    pub target: String,
    pub p: f64,
    pub p_raw: f64,
    pub horizon_h: Hour,
    pub evidence: Vec<Evidence>,
    /// the first hour this intent stood at p >= 0.5 (lead time); None below
    pub since: Option<Hour>,
    /// own states the intent bears on (for resolving it against what happened)
    pub states: Vec<StateId>,
    /// the force ratio (enemy / own) at the time, for the tendencies
    pub ratio: f64,
    /// the own state was empty
    pub empty: bool,
}

fn r3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

impl Intent {
    pub fn json(&self) -> Value {
        json!({"id": self.id, "kind": self.kind.name(), "actor": self.actor, "target": self.target,
               "p": r3(self.p), "p_raw": r3(self.p_raw), "horizon_h": self.horizon_h, "since": self.since,
               "evidence": self.evidence.iter().map(|e| json!({"fact": e.fact, "value": r3(e.value),
                   "weight": r3(e.weight)})).collect::<Vec<_>>()})
    }
}

pub fn sigmoid(z: f64) -> f64 {
    1.0 / (1.0 + (-z).exp())
}

pub fn logit(p: f64) -> f64 {
    let p = p.clamp(1e-4, 1.0 - 1e-4);
    (p / (1.0 - p)).ln()
}

/// A logit under construction: the bias plus named factors.
struct Score {
    z: f64,
    ev: Vec<Evidence>,
}

impl Score {
    fn new(bias: f64) -> Score {
        Score {
            z: bias,
            ev: vec![Evidence {
                fact: "bias".into(),
                value: 1.0,
                weight: bias,
            }],
        }
    }
    fn add(&mut self, fact: impl Into<String>, value: f64, weight: f64) {
        if value == 0.0 {
            return;
        }
        self.z += weight * value;
        self.ev.push(Evidence {
            fact: fact.into(),
            value,
            weight: weight * value,
        });
    }
    fn p(&self) -> f64 {
        sigmoid(self.z)
    }
}

pub struct Ctx<'a> {
    pub view: &'a View,
    pub mem: &'a Memory,
    pub params: &'a Params,
    pub priors: &'a Learner,
}

fn intent(
    kind: IntentKind,
    actor: &str,
    target: String,
    s: Score,
    horizon: Hour,
    states: Vec<StateId>,
) -> Intent {
    Intent {
        id: format!("{}:{}:{}", kind.name(), actor, target),
        kind,
        actor: actor.to_string(),
        target,
        p: s.p(),
        p_raw: s.p(),
        horizon_h: horizon,
        evidence: s.ev,
        since: None,
        states,
        ratio: 0.0,
        empty: false,
    }
}

// The prior weights (each a modelling choice; the learner's calibration corrects the scale per kind).
const ATTACK_BIAS: f64 = -2.5; // a quiet war segment is attacked within a week rarely
const W_MASSING: f64 = 1.0; // per unit of ln(enemy / own): an even front is neutral, 3:1 is +1.1
const W_EMPTY: f64 = 1.5; // the AI walks into an empty province without a battle (game fact)
const W_ATTACKED: f64 = 2.0; // an attack already running here goes on
const W_TREND: f64 = 0.6; // divisions arriving opposite us (share of growth in 72 h, clipped -1..2)
const W_TENDENCY: f64 = 0.7; // the ratio this opponent has attacked at before is reached
const W_AIR: f64 = 0.5; // enemy air superiority over the segment

/// Attack intents for every war segment (every hour: cheap).
pub fn attacks(c: &Ctx, segs: &[SegmentForce]) -> Vec<Intent> {
    let now = c.view.hour;
    let before = c.mem.ago(now, 72);
    let window: Vec<&super::Obs> = c.mem.obs.iter().filter(|o| o.hour >= now - 72).collect();
    let air_share: BTreeMap<StateId, f64> = c
        .view
        .air
        .iter()
        .filter(|a| a.enemy + a.own > 0.0)
        .flat_map(|a| {
            a.states
                .iter()
                .map(move |s| (*s, a.enemy / (a.enemy + a.own)))
        })
        .collect();
    let mut out = Vec::new();
    for s in segs.iter().filter(|s| s.relation_war) {
        let enemy = s.seen + 0.5 * s.remembered;
        let ratio = (enemy + 0.5) / (s.own + 0.5);
        let mut sc = Score::new(ATTACK_BIAS);
        sc.add("massing_ln_ratio", ratio.ln(), W_MASSING);
        let empty = s.own <= 0.0;
        if empty && enemy > 0.0 {
            sc.add("own_empty_enemy_across", 1.0, W_EMPTY);
        }
        if window.iter().any(|o| o.attacked.contains(&s.own_state)) {
            sc.add("enemy_attacking_here_72h", 1.0, W_ATTACKED);
        }
        if let Some(b) = before {
            let then: f64 = s.enemy_states.iter().filter_map(|x| b.seen.get(x)).sum();
            if then > 0.0 || s.seen > 0.0 {
                let growth = ((s.seen - then) / then.max(1.0)).clamp(-1.0, 2.0);
                sc.add("seen_growth_72h", growth, W_TREND);
            }
        }
        if let Some(t) = c.priors.tendency(&s.tag) {
            if t.attacks.n >= 3 {
                let usual = t.attacks.ratio_sum / t.attacks.n as f64;
                if ratio >= usual {
                    sc.add("ratio_at_or_above_its_attack_ratio", 1.0, W_TENDENCY);
                }
            }
        }
        if let Some(a) = s
            .enemy_states
            .iter()
            .chain(std::iter::once(&s.own_state))
            .find_map(|x| air_share.get(x))
        {
            sc.add("enemy_air_share_minus_half", (a - 0.5) * 2.0, W_AIR);
        }
        let horizon = if empty && enemy > 0.0 {
            72
        } else {
            c.params.horizon_h
        };
        let mut i = intent(
            IntentKind::Attack,
            &s.tag,
            s.key.clone(),
            sc,
            horizon,
            vec![s.own_state],
        );
        i.ratio = ratio;
        i.empty = empty;
        out.push(i);
    }
    out
}

/// Every other intent (once a game day).
pub fn daily(c: &Ctx, segs: &[SegmentForce], forces: &[EnemyForce]) -> Vec<Intent> {
    let mut out = Vec::new();
    out.extend(through_neutral(c));
    out.extend(naval_invasions(c));
    out.extend(declarations_and_joins(c));
    out.extend(counter_attacks(c, segs));
    out.extend(collapses(c, forces));
    out.extend(capitulations(c));
    out
}

/// An enemy army standing in a neutral's border states, a neutral guaranteed by an enemy, our war goal on
/// the neutral (the enemy marches in when we declare).
pub fn through_neutral(c: &Ctx) -> Vec<Intent> {
    let v = c.view;
    let mut out = Vec::new();
    for b in v
        .borders
        .iter()
        .filter(|b| !b.hostile && !v.hostile.contains(&b.tag))
    {
        let foreign = b.hostile_divs.unwrap_or(0.0);
        let guarantors: Vec<Tag> = v
            .guarantors_of(&b.tag)
            .into_iter()
            .filter(|g| v.enemies.contains(g))
            .collect();
        if foreign <= 0.0 && guarantors.is_empty() {
            continue;
        }
        let mut sc = Score::new(-2.5);
        sc.add(
            "enemy_divisions_in_neutral_border_states_ln1p",
            foreign.ln_1p(),
            1.5,
        );
        if !guarantors.is_empty() {
            sc.add("neutral_guaranteed_by_an_enemy", 1.0, 1.0);
        }
        if v.war_goals.contains(&b.tag) {
            sc.add("our_war_goal_on_the_neutral", 1.0, 0.5);
        }
        let actor = guarantors
            .first()
            .cloned()
            .unwrap_or_else(|| "*".to_string());
        out.push(intent(
            IntentKind::ThroughNeutral,
            &actor,
            format!("country:{}", b.tag),
            sc,
            c.params.horizon_h,
            b.own_states.clone(),
        ));
    }
    out
}

/// A naval invasion against an own coastal state: enemy dominance in the adjacent sea regions, fleets and
/// transports seen there, the state empty, a port, its victory points, the opponent's history and script.
pub fn naval_invasions(c: &Ctx) -> Vec<Intent> {
    let v = c.view;
    if v.enemies.is_empty() || v.coasts.is_empty() {
        return Vec::new();
    }
    let seas: BTreeMap<i64, &super::SeaRegion> = v.seas.iter().map(|s| (s.id, s)).collect();
    let mut out = Vec::new();
    for coast in v.coasts.iter().filter(|x| v.is_own(x.state)) {
        let dom = coast
            .seas
            .iter()
            .filter_map(|s| seas.get(s))
            .filter(|s| s.enemy > 0.0)
            .map(|s| s.enemy / (s.enemy + s.own))
            .fold(0.0f64, f64::max);
        let fleets: Vec<&super::FleetSeen> = v
            .fleets
            .iter()
            .filter(|f| coast.seas.contains(&f.sea) && v.enemies.contains(&f.tag))
            .collect();
        if dom <= 0.0 && fleets.is_empty() {
            continue;
        }
        // the actor: the enemy whose ships are seen, else any enemy at war (sea dominance is per side)
        let actor = fleets
            .first()
            .map(|f| f.tag.clone())
            .unwrap_or_else(|| "*".into());
        let mut sc = Score::new(-5.0);
        sc.add("enemy_sea_dominance_share", dom, 2.0);
        let empty = v.own(coast.state) <= 0.0;
        if empty {
            sc.add("own_coast_empty", 1.0, 1.0);
        }
        if coast.port {
            sc.add("port", 1.0, 0.7);
        }
        sc.add("victory_points_ln1p", coast.vp.ln_1p(), 0.3);
        let transports: f64 = fleets.iter().map(|f| f.transports).sum();
        let ships: f64 = fleets.iter().map(|f| f.ships).sum();
        if transports > 0.0 {
            sc.add("transports_seen", 1.0, 2.0);
        }
        if ships > 0.0 {
            sc.add("enemy_fleet_seen", 1.0, 0.8);
        }
        let tag_for_hist = if actor == "*" {
            None
        } else {
            Some(actor.as_str())
        };
        if let Some(t) = tag_for_hist.and_then(|t| c.priors.tendency(t)) {
            if t.landings.n > 0 && empty {
                sc.add(
                    "lands_on_empty_coasts",
                    t.landings.on_empty as f64 / t.landings.n as f64,
                    1.0,
                );
            }
        }
        let script = match tag_for_hist {
            Some(t) => c.priors.script_toward(
                t,
                &["invade", "naval_invasion_focus", "invasion_unit_request"],
                &v.player,
            ),
            None => v
                .enemies
                .iter()
                .map(|t| {
                    c.priors.script_toward(
                        t,
                        &["invade", "naval_invasion_focus", "invasion_unit_request"],
                        &v.player,
                    )
                })
                .fold(0.0, f64::max),
        };
        if script > 0.0 {
            sc.add("ai_script_invade_toward_us", (script / 100.0).min(1.0), 1.0);
        }
        let mut i = intent(
            IntentKind::NavalInvasion,
            &actor,
            format!("coast:{}", coast.state),
            sc,
            c.params.invasion_horizon_h,
            vec![coast.state],
        );
        i.empty = empty;
        out.push(i);
    }
    out
}

/// Countries at peace with us: a declaration (script hostility, massing on our border, tension, a focus
/// naming us) or a join (faction with an enemy, a guarantee of an enemy's victim, the learned rate).
pub fn declarations_and_joins(c: &Ctx) -> Vec<Intent> {
    let v = c.view;
    let me = v.player.as_str();
    let mut cands: BTreeSet<Tag> = BTreeSet::new();
    for b in &v.borders {
        cands.insert(b.tag.clone());
    }
    for r in &v.relations {
        cands.insert(r.from.clone());
        if !r.to.is_empty() {
            cands.insert(r.to.clone());
        }
    }
    cands.extend(v.ledger.keys().cloned());
    cands.extend(v.focus.keys().cloned());
    cands.extend(c.priors.scripted_against(me));
    let our_faction = v.faction_of(me);
    let first_seen_enemy: BTreeMap<&Tag, Hour> = v
        .enemies
        .iter()
        .map(|e| {
            (
                e,
                c.mem
                    .obs
                    .iter()
                    .find(|o| o.enemies.contains(e))
                    .map(|o| o.hour)
                    .unwrap_or(v.hour),
            )
        })
        .collect();
    let mut out = Vec::new();
    for t in cands {
        if t == me || t.is_empty() || v.enemies.contains(&t) || v.capitulated.contains(&t) {
            continue;
        }
        if our_faction.is_some() && v.faction_of(&t) == our_faction {
            continue;
        }
        // join: bound to someone already at war with us
        let faction = v.faction_of(&t);
        let faction_enemy: Vec<&Tag> = v
            .enemies
            .iter()
            .filter(|e| faction.is_some() && v.faction_of(e) == faction)
            .collect();
        let guarantees_victim: Vec<Tag> = v
            .relations
            .iter()
            .filter(|r| r.kind == "guarantee" && r.from == t && v.enemies.contains(&r.to))
            .map(|r| r.to.clone())
            .collect();
        if !faction_enemy.is_empty() || !guarantees_victim.is_empty() {
            let mut sc = Score::new(-3.0);
            if !faction_enemy.is_empty() {
                sc.add("faction_member_at_war_with_us", 1.0, 3.5);
            }
            if !guarantees_victim.is_empty() {
                sc.add("guarantees_a_country_at_war_with_us", 1.0, 3.0);
            }
            if let Some(tn) = c.priors.tendency(&t) {
                if tn.joins.opportunities > 0 {
                    sc.add(
                        "learned_join_rate_minus_half",
                        tn.joins.joined as f64 / tn.joins.opportunities as f64 - 0.5,
                        2.0,
                    );
                }
            }
            // a country that has stayed out a month after the war began is choosing to stay out
            let started = faction_enemy
                .iter()
                .copied()
                .chain(guarantees_victim.iter())
                .filter_map(|e| first_seen_enemy.get(e))
                .min()
                .copied()
                .unwrap_or(v.hour);
            if v.hour - started > 24 * 30 {
                sc.add("stayed_out_30_days", 1.0, -2.0);
            }
            out.push(intent(
                IntentKind::Join,
                &t,
                format!("country:{t}"),
                sc,
                c.params.horizon_h,
                Vec::new(),
            ));
            continue;
        }
        // declaration
        let script = c.priors.script_toward(
            &t,
            &[
                "declare_war",
                "prepare_for_war",
                "antagonize",
                "conquer",
                "invade",
            ],
            me,
        );
        let border = v.borders.iter().find(|b| b.tag == t);
        let massing = border.and_then(|b| b.neighbour_divs).map(|n| {
            let own = border.map(|b| b.own_divs).unwrap_or(0.0);
            ((n + 0.5) / (own + 0.5)).ln()
        });
        let focus_names_us = v
            .focus
            .get(&t)
            .map(|fs| {
                fs.iter()
                    .any(|f| f.to_ascii_uppercase().contains(&me.to_ascii_uppercase()))
            })
            .unwrap_or(false);
        if script <= 0.0 && massing.unwrap_or(0.0) <= 0.0 && !focus_names_us {
            continue;
        }
        let mut sc = Score::new(-4.0);
        if script > 0.0 {
            sc.add("ai_script_hostile_to_us", (script / 100.0).min(2.0), 1.0);
        }
        if let Some(m) = massing {
            sc.add("border_massing_ln_ratio", m.max(0.0), 0.5);
        }
        if focus_names_us {
            sc.add("visible_focus_names_us", 1.0, 1.5);
        }
        if let Some(wt) = v.world_tension {
            sc.add("world_tension_minus_half", wt - 0.5, 1.5);
        }
        out.push(intent(
            IntentKind::Declare,
            &t,
            format!("country:{t}"),
            sc,
            24 * 30,
            Vec::new(),
        ));
    }
    out
}

/// An own state in the enemy's former land (our advance), worn or outnumbered by what is seen around it.
pub fn counter_attacks(c: &Ctx, segs: &[SegmentForce]) -> Vec<Intent> {
    let v = c.view;
    let now = v.hour;
    let mut by_state: BTreeMap<StateId, (f64, Tag)> = BTreeMap::new();
    for s in segs.iter().filter(|s| s.relation_war) {
        let e = by_state.entry(s.own_state).or_insert((0.0, s.tag.clone()));
        if s.band.mean > e.0 {
            *e = (s.band.mean, s.tag.clone());
        }
    }
    let mut out = Vec::new();
    for (st, (enemy, tag)) in by_state {
        let owner = v.owner.get(&st);
        if owner.is_none() || owner == Some(&v.player) || !v.is_own(st) {
            continue;
        }
        let own = v.own(st);
        let mut sc = Score::new(-2.0);
        sc.add(
            "enemy_vs_own_ln_ratio",
            ((enemy + 0.5) / (own + 0.5)).ln(),
            1.0,
        );
        if let Some(o) = v.own_org.get(&st) {
            sc.add("own_org_deficit", 1.0 - o.clamp(0.0, 1.0), 2.0);
        }
        if c.mem
            .obs
            .iter()
            .any(|o| o.hour >= now - 72 && o.attacked.contains(&st))
        {
            sc.add("enemy_attacking_here_72h", 1.0, 1.5);
        }
        let mut i = intent(
            IntentKind::CounterAttack,
            &tag,
            format!("advance:{st}"),
            sc,
            72,
            vec![st],
        );
        i.ratio = (enemy + 0.5) / (own + 0.5);
        out.push(i);
    }
    out
}

/// The enemy's front breaking: its seen force shrinking over a week, our battles won, its organisation low,
/// its states falling to us, the casualty ratio.
pub fn collapses(c: &Ctx, forces: &[EnemyForce]) -> Vec<Intent> {
    let v = c.view;
    let now = v.hour;
    let Some(week) = c.mem.oldest_within(now, 24 * 7) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for f in forces.iter().filter(|f| v.enemies.contains(&f.tag)) {
        let then = week.seen_by_tag.get(&f.tag).copied().unwrap_or(0.0);
        if then <= 0.0 && f.seen <= 0.0 {
            continue;
        }
        let mut sc = Score::new(-2.5);
        let drop = ((then - f.seen) / then.max(1.0)).clamp(-1.0, 1.0);
        sc.add("seen_force_drop_7d", drop, 2.0);
        let (won, all) = c
            .mem
            .obs
            .iter()
            .filter(|o| o.hour >= now - 72)
            .fold((0u32, 0u32), |a, o| {
                (a.0 + o.battles_won.0, a.1 + o.battles_won.1)
            });
        if all > 0 {
            sc.add(
                "battles_won_share_minus_half",
                won as f64 / all as f64 - 0.5,
                2.0,
            );
        }
        if let Some(o) = c.mem.latest().and_then(|o| o.enemy_org.get(&f.tag)) {
            let share = if *o > 1.5 { (o / 60.0).min(1.0) } else { *o };
            sc.add("enemy_org_deficit", 1.0 - share, 1.5);
        }
        if let Some((theirs, ours)) = v.casualties.get(&f.tag) {
            if *theirs > 0.0 && *ours > 0.0 {
                sc.add(
                    "casualty_ln_ratio",
                    (theirs / ours).ln().clamp(-2.0, 2.0),
                    0.5,
                );
            }
        }
        let gained = week
            .enemy_held
            .iter()
            .filter(|(s, t)| **t == f.tag && v.is_own(**s))
            .count();
        sc.add("states_taken_from_it_7d", gained.min(6) as f64, 0.3);
        out.push(intent(
            IntentKind::Collapse,
            &f.tag,
            format!("country:{}", f.tag),
            sc,
            c.params.horizon_h,
            Vec::new(),
        ));
    }
    out
}

/// A capitulation within the horizon from surrender progress and its rate (the enemy's, and our own).
pub fn capitulations(c: &Ctx) -> Vec<Intent> {
    let v = c.view;
    let now = v.hour;
    let horizon = 24 * 30;
    let mut rows: Vec<(Tag, f64, f64)> = v
        .surrender
        .iter()
        .map(|(t, (s, l))| (t.clone(), *s, *l))
        .collect();
    if let Some((s, l)) = v.own_surrender {
        rows.push((v.player.clone(), s, l));
    }
    let week = c.mem.oldest_within(now, 24 * 7);
    let mut out = Vec::new();
    for (t, s, lim) in rows {
        let lim = if lim > 0.0 { lim } else { 1.0 };
        let mut sc;
        let then = if t == v.player {
            None
        } else {
            week.and_then(|w| w.surrender.get(&t).map(|x| (w.hour, *x)))
        };
        match then {
            Some((h, x)) if now > h && s > x => {
                let rate = (s - x) / (now - h) as f64;
                let eta = (lim - s).max(0.0) / rate;
                sc = Score::new(0.0);
                sc.add(
                    "eta_margin_share",
                    (horizon as f64 - eta) / (0.25 * horizon as f64),
                    1.0,
                );
                sc.ev.push(Evidence {
                    fact: "eta_h".into(),
                    value: eta,
                    weight: 0.0,
                });
            }
            _ => {
                sc = Score::new(-9.0);
                sc.add("surrender_share", s / lim, 10.0);
            }
        }
        if s <= 0.0 {
            continue;
        }
        out.push(intent(
            IntentKind::Capitulation,
            &t,
            format!("country:{t}"),
            sc,
            horizon,
            Vec::new(),
        ));
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct JoinRisk {
    pub tag: Tag,
    pub p: f64,
    pub why: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct JoinAnswer {
    pub joiners: Vec<JoinRisk>,
    /// the reads the answer lacked (a blind answer is not an empty list)
    pub unread: Vec<String>,
}

/// Who comes in if the player declares on `target`: its guarantors, its faction, its overlord, countries
/// whose AI script protects it, and who joined with it in earlier runs.
pub fn joins_if_declared(v: &View, p: &Params, l: &Learner, target: &str) -> JoinAnswer {
    let mut m: BTreeMap<Tag, JoinRisk> = BTreeMap::new();
    let put = |m: &mut BTreeMap<Tag, JoinRisk>, t: &str, p: f64, why: String| {
        if t == v.player || t == target || t.is_empty() {
            return;
        }
        let e = m.entry(t.to_string()).or_insert(JoinRisk {
            tag: t.to_string(),
            p: 0.0,
            why: Vec::new(),
        });
        e.p = e.p.max(p);
        e.why.push(why);
    };
    let g_rate = l.join_rate("guarantee").unwrap_or(p.p_guarantor_joins);
    for g in v.guarantors_of(target) {
        put(&mut m, &g, g_rate, format!("guarantees {target}"));
    }
    if let Some(f) = v.faction_of(target) {
        for x in v.faction_members(&f) {
            put(
                &mut m,
                &x,
                l.join_rate("faction").unwrap_or(p.p_faction_joins),
                format!("{f} with {target}"),
            );
        }
    }
    for r in v
        .relations
        .iter()
        .filter(|r| r.kind == "subject" && r.to == target)
    {
        put(&mut m, &r.from, 0.95, format!("overlord of {target}"));
    }
    for (t, val) in l.scripts_protecting(target) {
        put(
            &mut m,
            &t,
            (val / 200.0).clamp(0.0, 0.6),
            format!("ai script protects {target} ({val})"),
        );
    }
    for (t, n, of) in l.joined_with(target) {
        put(
            &mut m,
            &t,
            (n as f64 / of.max(1) as f64).min(0.95),
            format!("joined {target}'s war in {n} of {of} runs"),
        );
    }
    let mut joiners: Vec<JoinRisk> = m.into_values().collect();
    joiners.sort_by(|a, b| b.p.partial_cmp(&a.p).unwrap_or(std::cmp::Ordering::Equal));
    let mut unread = Vec::new();
    if let Some(r) = v.unread.get("public_relations") {
        unread.push(r.clone());
    }
    JoinAnswer { joiners, unread }
}
