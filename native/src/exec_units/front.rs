//! PIECE 1: THE FRONT MODEL, computed once per picture.
//!
//! A segment is the contact of one own state with the land of one neighbour country: its own
//! border provinces against that country's provinces across (province level when the map read
//! gives provinces, state level otherwise). Every neighbour is a segment, at war or not, so the
//! declaration rule can ask "is the border with the target and its guarantors manned" before
//! the war ([`FrontModel::coverage`]).
//!
//! Per segment: own divisions and their effective strength, the enemy divisions the player's map
//! shows across, frontage (contact provinces), terrain, river, forts on both sides, supply on
//! both sides (the enemy's is unread: None), air and weather, the odds of an attack and of a
//! defence ([`super::odds`]), the divisions needed to hold it at the stated confidence, and the
//! value of attacking it (victory points and ground across, per expected day).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{json, Value};

use super::odds::{self, Fighter, Ground, GroundRules, Odds};
use super::world::{ProvId, StateId, TemplateBook, World};

/// How a segment relates to us.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Relation {
    /// at war with the country across
    War,
    /// hostile without a war relation (occupation, or named as an enemy to the read)
    Hostile,
    /// a neighbour at peace
    Peace,
}

/// The answer the declaration rule needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    Held,
    Thin,
    Empty,
}

impl Coverage {
    pub fn name(self) -> &'static str {
        match self {
            Coverage::Held => "held",
            Coverage::Thin => "thin",
            Coverage::Empty => "empty",
        }
    }
}

/// Parameters of the model. Each is a modelling choice with its reason; plan rows under
/// `units.front` override them.
#[derive(Clone, Debug, PartialEq)]
pub struct FrontParams {
    /// the enemy is conserved over its segments ([`conserve`]); false only in a replay that
    /// shows what the unconserved charge would do (no plan key)
    pub conserve: bool,
    /// defence odds a held segment must reach (above even: a hold that loses half the time is
    /// not a hold)
    pub hold_confidence: f64,
    /// divisions per contact province a held war border keeps at least: an empty province on a
    /// front is walked into without a battle (game fact), so every contact province needs one
    pub per_province: f64,
    /// contact provinces assumed when the map read has no provinces for the pair: the mean of
    /// state contacts measured from the map files (about 8 provinces over 3-4 states)
    pub frontage_default: f64,
    /// an unseen enemy division counts as this many line infantry (1: as strong as ours)
    pub enemy_class: f64,
    /// attack odds an attack is worth starting at
    pub attack_confidence: f64,
    /// the attacked side's divisions are entrenched when the front stood still
    pub entrenched: bool,
    /// terrain key -> attacker's attack modifier (common/terrain via hoi4_sim; empty: 0)
    pub terrain_attack: HashMap<String, f64>,
    /// the enemy reinforcement an attack is sized against beyond what is seen, as a share of the
    /// divisions seen there (at least one division's worth): what can reach the stretch before
    /// the attack resolves. The enemy reader's expectation (4.5 to 7.5 times what was seen on
    /// live beds) sizes holds only
    pub reinforce_share: f64,
    /// days an attack at full odds takes to take a stretch (the shapes' own figure,
    /// `units.shapes.days_per_stretch` read by [`super::alloc::ShapeParams`]): how long a hold
    /// stands against the enemy before it breaks, in the shapes' currency
    pub days_per_stretch: f64,
}

impl Default for FrontParams {
    fn default() -> Self {
        FrontParams {
            conserve: true,
            hold_confidence: 0.6,
            per_province: 1.0,
            frontage_default: 2.0,
            enemy_class: 1.0,
            attack_confidence: 0.65,
            entrenched: true,
            terrain_attack: HashMap::new(),
            reinforce_share: 0.5,
            days_per_stretch: super::alloc::ShapeParams::default().days_per_stretch,
        }
    }
}

impl FrontParams {
    pub fn from_plan(plan: &Value) -> FrontParams {
        let mut p = FrontParams::default();
        let f = &plan["units"]["front"];
        let get = |k: &str, d: f64| f[k].as_f64().unwrap_or(d);
        p.hold_confidence = get("hold_confidence", p.hold_confidence);
        p.per_province = get("per_province", p.per_province);
        p.frontage_default = get("frontage_default", p.frontage_default);
        p.enemy_class = get("enemy_class", p.enemy_class);
        p.attack_confidence = get("attack_confidence", p.attack_confidence);
        p.reinforce_share = get("reinforce_share", p.reinforce_share).max(0.0);
        p.days_per_stretch = super::alloc::ShapeParams::from_plan(plan).days_per_stretch;
        if let Some(m) = f["terrain_attack"].as_object() {
            for (k, v) in m {
                if let Some(x) = v.as_f64() {
                    p.terrain_attack.insert(k.clone(), x);
                }
            }
        }
        p
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub key: String,
    pub own_state: StateId,
    pub tag: String,
    pub relation: Relation,
    pub enemy_states: Vec<StateId>,
    pub own_provinces: Vec<ProvId>,
    pub enemy_provinces: Vec<ProvId>,
    /// an own province of the state away from the contact (withdrawal and reserve post)
    pub rear: Option<ProvId>,
    pub frontage: f64,
    /// own division indexes standing in the own state
    pub own: Vec<usize>,
    pub own_value: f64,
    pub enemy: Option<f64>,
    /// the enemy's best single concentration here (seen plus its whole free mass, the reader's
    /// worst case) before the enemy was conserved over its segments; `enemy` is the conserved charge
    pub enemy_worst: Option<f64>,
    /// the enemy reader's mean here (seen plus its share of the reader's expected unseen force):
    /// the enemy's free mass is conserved from the mean ([`conserve`]); the worst case only sizes
    /// the reserve's answer to a concentration
    pub enemy_expected: Option<f64>,
    /// the ground on our side of the contact (what a defence has)
    pub own_terrain: f64,
    /// the enemy divisions the reads show next to it (before the enemy reader's expectation)
    pub enemy_seen: Option<f64>,
    /// the enemy an attack here is sized against: what is seen plus this stretch's share of the
    /// enemy's unseen reserve (the reader's mean, which splits that reserve across the stretches
    /// it can reach within the horizon, so it is counted once over the front). `enemy` is the
    /// hold's worst case; charging that on every stretch charged the whole reserve everywhere
    /// and no attack ever reached its confidence
    pub enemy_attack: Option<f64>,
    pub terrain: f64,
    pub river: f64,
    pub enemy_forts: f64,
    pub own_forts: f64,
    pub own_supply: Option<f64>,
    pub enemy_supply: Option<f64>,
    pub air_share: Option<f64>,
    pub weather: f64,
    pub planning: f64,
    /// a plan stands on its divisions and the army does not move (an army of theirs has a front
    /// or offensive line and is not executing): only then does their planning grow
    pub plan_stands: bool,
    /// an army holding here executes its offensive (a preparation would stop it)
    pub offensive_moving: bool,
    pub attack: Odds,
    /// the attack odds against what the segment is expected to meet (the seen enemy, or the
    /// enemy reader's mean when higher; never its concentrated worst case): what an attack
    /// decision reads (the worst case is a holding figure)
    pub attack_mean: Odds,
    pub defend: Odds,
    /// divisions (line infantry) needed to hold at the confidence
    pub need: usize,
    /// the need if the country across were at war with us (the declaration rule asks this of
    /// the target and its guarantors before the war: every contact province manned at least)
    pub need_if_war: usize,
    /// the divisions the odds alone ask against the enemy read across (no frontage floor): what
    /// the enemy next to the segment can attack with, at the hold confidence
    pub need_by_odds: usize,
    /// the same against the enemy seen next to it only (no expectation added): the part of
    /// `need_by_odds` that adds up over segments (the enemy reader's reserve can stand at one
    /// segment at a time, so its share counts once where segments are summed)
    pub need_by_odds_seen: usize,
    /// `need_by_odds` against the enemy's best single concentration (before the enemy was
    /// conserved): what a stretch the reserve cannot reach holds by itself
    pub need_by_odds_worst: usize,
    /// the need's inputs (the decision contract): the enemy's free mass pinned by our
    /// offensives in progress on its other segments (not charged here), the days the reserve
    /// needs to reach this border (None: unread or unreachable, counted against a smaller need),
    /// and the defenders that hold until it arrives (None when the relief is unread)
    pub enemy_pinned: f64,
    pub relief_days: Option<f64>,
    pub need_by_time: Option<usize>,
    pub coverage: Coverage,
    /// victory points and ground across
    pub value: f64,
    /// battles of ours on this segment: (we attack, we win)
    pub battles: Vec<(bool, Option<bool>)>,
}

impl Segment {
    pub fn json(&self) -> Value {
        json!({"key": self.key, "own_state": self.own_state, "tag": self.tag,
               "relation": format!("{:?}", self.relation), "enemy_states": self.enemy_states,
               "frontage": self.frontage, "own": self.own.len(), "enemy": self.enemy,
               "need": self.need, "coverage": self.coverage.name(), "enemy_pinned": (self.enemy_pinned * 10.0).round() / 10.0,
               "relief_days": self.relief_days.map(|d| (d * 10.0).round() / 10.0), "need_by_time": self.need_by_time,
               "attack_p": (self.attack.p * 1000.0).round() / 1000.0,
               "defend_p": (self.defend.p * 1000.0).round() / 1000.0,
               "river": self.river, "forts": self.enemy_forts, "supply": self.own_supply,
               "air": self.air_share, "weather": self.weather, "value": self.value})
    }
}

/// A whole front against one country: its segments.
#[derive(Clone, Debug, PartialEq)]
pub struct Front {
    pub tag: String,
    pub relation: Relation,
    pub segments: Vec<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct FrontModel {
    pub segments: Vec<Segment>,
    pub by_key: HashMap<String, usize>,
    pub fronts: Vec<Front>,
    /// state -> segments of that own state
    pub by_state: HashMap<StateId, Vec<usize>>,
    /// division -> the segment of the state it stands in (first one when a state faces two)
    pub div_segment: HashMap<usize, usize>,
    /// a short fingerprint of what allocation depends on (see [`FrontModel::signature`])
    pub signature: u64,
    /// every division's attack figure (by division index), for odds of a force not standing on
    /// one stretch, and the attack pool's figures in the allocation's shapes
    pub fighters: Vec<Fighter>,
    /// the reserve that answers the enemy's best single concentration: the most divisions any
    /// segment needs against that concentration beyond its conserved hold, behind the line
    /// counted ([`conserve`]): the recorded demand
    pub reserve_answer: usize,
    /// the line part of that answer (the most any segment's first line needs beyond its
    /// conserved hold): what the allocation withholds from the attack, net of what the attack
    /// leaves uncommitted
    pub reserve_line: usize,
}

/// ONE ENEMY, NOT ONE PER SEGMENT (beds 677fb02a-1403 and 253fe3db-1912: every Polish segment was
/// charged the enemy's whole unseen worst case, 430 charged against 43 seen, a hold need of 161 with
/// 118 divisions owned, and no attack was ever funded). Per enemy, its free mass U is the reader's
/// mean unseen force over its segments (sum of each mean's excess over what is seen; the worst
/// case's largest excess when no mean was read: the reader repeats the same unseen pool on each
/// segment); each segment is charged what is seen there plus U's share by frontage
/// (what can come at it), so the charges of one enemy sum to seen + U. Its best single
/// concentration (seen + U on one segment) is answered by the reserve: `reserve_answer` is the
/// most any segment's need against it exceeds its conserved need. A truly superior enemy stays
/// superior: what is seen is never spread. The enemy facing our offensive keeps its share there.
fn conserve(m: &mut FrontModel, w: &World, book: &TemplateBook, p: &FrontParams, r: &GroundRules) {
    // per enemy: (free mass from the reader's mean, its worst single excess, frontage, any mean read)
    let mut free: HashMap<String, (f64, f64, f64, bool)> = HashMap::new();
    for s in &m.segments {
        let (Some(worst), seen) = (s.enemy, s.enemy_seen.unwrap_or(0.0)) else {
            continue;
        };
        let e = free.entry(s.tag.clone()).or_default();
        if let Some(x) = s.enemy_expected {
            e.0 += (x - seen).max(0.0);
            e.3 = true;
        }
        e.1 = e.1.max((worst - seen).max(0.0));
        e.2 += s.frontage.max(1.0);
    }
    // FREE MASS FROM THE MEAN (bed253 1939.08.30: the worst excess, 60 unseen over 44 seen, was
    // charged as Poland's free mass, about twice its real army): the reader's mean unseen force
    // over the segments it can reach is what is charged; with no mean read the worst stands (an
    // unread input counts against the action)
    let free: HashMap<String, (f64, f64, f64)> = free
        .into_iter()
        .map(|(t, (mean, hi, f, read))| (t, (if read { mean.min(hi) } else { hi }, hi, f)))
        .collect();
    let foe = Fighter {
        class: p.enemy_class,
        ..Fighter::infantry()
    };
    // WHAT AN ATTACK IN PROGRESS PINS (the recorded Polish beds: the cut-off border was asked 44
    // to 58 divisions against the enemy's whole free mass while our offensive tied that mass
    // down elsewhere; 4 or more standing there lost nothing in 18 of 18 wars): where our
    // offensive executes on a segment of an enemy, the enemy must stop it there, with the
    // defenders that hold it to our hold confidence; what of those it does not show there comes
    // from its free mass, which is then not free to strike our quiet borders. Per enemy: the
    // mass pinned, and the frontage of its segments where nothing of ours moves.
    let mut pinned: HashMap<String, (f64, f64)> = HashMap::new();
    for s in &m.segments {
        let e = pinned.entry(s.tag.clone()).or_default();
        if !s.offensive_moving {
            e.1 += s.frontage.max(1.0);
            continue;
        }
        let ours: Vec<Fighter> = s
            .own
            .iter()
            .filter_map(|i| m.fighters.get(*i).copied())
            .collect();
        if ours.is_empty() {
            continue;
        }
        let r = &r.for_foe(&w.side, &s.tag);
        let g = Ground {
            terrain: s.terrain,
            river: s.river,
            forts: s.enemy_forts,
            planning: s.planning,
            air_share: s.air_share,
            weather: s.weather,
            frontage: s.frontage,
            entrenched: p.entrenched,
        };
        let stop = (1..=96)
            .find(|n| odds::closed_form(&ours, &vec![foe; *n], &g, r).p <= 1.0 - p.hold_confidence)
            .unwrap_or(96) as f64;
        e.0 += (stop - s.enemy_seen.unwrap_or(0.0)).max(0.0);
    }
    let (mut answer, mut line_answer) = (0, 0);
    for s in m.segments.iter_mut() {
        let (Some(worst), Some(&(u, _, front))) = (s.enemy, free.get(&s.tag)) else {
            continue;
        };
        // this foe's side value (its war's ended battles; the neutral prior when none)
        let r = &r.for_foe(&w.side, &s.tag);
        let seen = s.enemy_seen.unwrap_or(0.0);
        let (pin, quiet) = pinned.get(&s.tag).copied().unwrap_or((0.0, front));
        // a quiet segment shares what the pinning leaves of the free mass over the quiet
        // frontage; a segment our offensive moves on keeps its frontage share (what it meets)
        let charged = if s.offensive_moving || pin <= 0.0 {
            seen + u * s.frontage.max(1.0) / front.max(1.0)
        } else {
            seen + (u - pin).max(0.0) * s.frontage.max(1.0) / quiet.max(1.0)
        };
        s.enemy_pinned = if s.offensive_moving { 0.0 } else { pin.min(u) };
        if charged + 0.5 >= worst {
            continue;
        }
        let g_def = Ground {
            terrain: s.own_terrain,
            river: s.river,
            forts: s.own_forts,
            planning: 0.0,
            air_share: s.air_share.map(|x| 1.0 - x),
            weather: s.weather,
            frontage: s.frontage,
            entrenched: true,
        };
        let foes = vec![foe; charged.round().max(0.0) as usize];
        let by_odds =
            odds::defenders_needed(&foes, Fighter::infantry(), &g_def, r, p.hold_confidence, 96);
        // A HOLD STANDS UNTIL ITS RELIEF ARRIVES: the reserve's march here (None: no reserve,
        // no route over our land, or unread; then the odds alone size it); the fewest
        // defenders the enemy charged here does not break before then, at the shapes' rate
        // (an attack at full odds takes a stretch in `days_per_stretch`)
        let relief = w
            .reserve_state
            .and_then(|o| w.reserve_hours(o, s.own_state))
            .filter(|h| h.is_finite())
            .map(|h| h / 24.0);
        let by_time = relief.map(|days| {
            let mut def: Vec<Fighter> = Vec::new();
            for n in 1..=by_odds.max(1) {
                def.push(Fighter::infantry());
                let o = odds::defence(&foes, &def, &g_def, r);
                let rate = (1.0 - o.p) * (o.ratio.min(4.0) / 4.0) / p.days_per_stretch.max(1e-6);
                if rate <= 0.0 || 1.0 / rate >= days {
                    return n;
                }
            }
            by_odds
        });
        // AN EMPTY PROVINCE IS WALKED INTO ONLY BY A DIVISION THAT IS THERE (game fact behind the
        // per-province floor): presence is needed in as many contact provinces as the enemy that
        // can attack here has divisions, never more than the frontage
        let floor = if s.relation == Relation::Peace && s.enemy.is_none() {
            0
        } else {
            (p.per_province * s.frontage.min(charged.ceil().max(1.0))).ceil() as usize
        };
        let need = floor.max(by_time.map_or(by_odds, |t| t.min(by_odds)));
        s.relief_days = relief;
        s.need_by_time = by_time;
        // THE RESERVE ANSWERS IN DEPTH: a hold is sized on its first line (defenders_needed
        // stops where the frontage's width is full), so on a narrow front the line's need against
        // the concentration equals the conserved one and nothing answered 40 against 10; the
        // reserve is what the concentration needs behind the line beyond what the conserved
        // enemy needs, both counted in depth (like against like). That is the recorded demand;
        // the allocation withholds only the line part (a recorded war bed: withholding the depth
        // too took 20 divisions from the operation for the western screen's worst case: the
        // defence must enable the offensive, not eat it)
        let in_depth = |n: f64| {
            defenders_in_depth(
                &vec![foe; n.round().max(0.0) as usize],
                &g_def,
                r,
                p.hold_confidence,
                96,
            )
        };
        line_answer = line_answer.max(s.need.saturating_sub(need));
        answer = answer
            .max(s.need.saturating_sub(need))
            .max(in_depth(worst).saturating_sub(in_depth(charged).max(need)));
        s.enemy = Some(charged);
        s.need = need;
        s.need_if_war = need.max(floor);
        s.need_by_odds = by_odds;
        s.need_by_odds_seen = s.need_by_odds_seen.min(by_odds);
        s.coverage = if need == 0 || s.own.len() >= need {
            Coverage::Held
        } else if s.own.is_empty() {
            Coverage::Empty
        } else {
            Coverage::Thin
        };
        let att: Vec<Fighter> = if w.foe_facts.contains_key(&s.tag) {
            s.own
                .iter()
                .map(|i| fighter_of(w, book, *i, false, Some(&s.tag)))
                .collect()
        } else {
            s.own
                .iter()
                .filter_map(|i| m.fighters.get(*i).copied())
                .collect()
        };
        let g_att = Ground {
            terrain: s.terrain,
            river: s.river,
            forts: s.enemy_forts,
            planning: s.planning,
            air_share: s.air_share,
            weather: s.weather,
            frontage: s.frontage,
            entrenched: p.entrenched,
        };
        s.attack = odds::closed_form(&att, &foes, &g_att, r);
        s.defend = odds::defence(
            &foes,
            &s.own
                .iter()
                .map(|i| fighter_of(w, book, *i, true, Some(&s.tag)))
                .collect::<Vec<_>>(),
            &g_def,
            r,
        );
    }
    m.reserve_answer = answer;
    m.reserve_line = line_answer;
}

/// The fewest infantry defenders, those behind the line counted (the odds' depth term), whose
/// defence odds against `att` reach `confidence`, up to `max`.
fn defenders_in_depth(
    att: &[Fighter],
    g: &Ground,
    r: &GroundRules,
    confidence: f64,
    max: usize,
) -> usize {
    if att.is_empty() {
        return 0;
    }
    let mut def = Vec::new();
    for n in 1..=max {
        def.push(Fighter::infantry());
        if odds::defence(att, &def, g, r).p >= confidence {
            return n;
        }
    }
    max
}

/// One of our divisions as the odds see it; against a named foe whose mix is known and with the
/// held statistics of its template and of our line template, its class is its power against that
/// foe over our line's (armour, piercing and hardness of both sides; foe_side.rs), else the
/// template's class.
fn fighter_of(
    w: &World,
    book: &TemplateBook,
    i: usize,
    defence: bool,
    foe: Option<&str>,
) -> Fighter {
    let d = &w.divs[i];
    let f = book.facts(d.template.as_deref());
    let stats = |t: Option<&str>| {
        t.and_then(|t| book.real.get(t))
            .map(|(_, v)| v)
            .filter(|v| v.is_object())
    };
    let vs = foe.and_then(|t| w.foe_facts.get(t)).and_then(|m| {
        super::foe_side::class_vs(
            stats(d.template.as_deref()),
            stats(w.own_line.as_deref()),
            Some(m),
        )
    });
    Fighter {
        class: vs.unwrap_or(if defence { f.defence } else { f.attack }),
        strength: d.strength,
        org: d.org,
        supply: d.supply,
        width: f.width,
    }
}

fn mean(v: impl Iterator<Item = f64>) -> Option<f64> {
    let (mut s, mut n) = (0.0, 0.0);
    for x in v {
        s += x;
        n += 1.0;
    }
    (n > 0.0).then_some(s / n)
}

impl FrontModel {
    pub fn build(w: &World, book: &TemplateBook, p: &FrontParams, r: &GroundRules) -> FrontModel {
        let mut m = FrontModel {
            fighters: (0..w.divs.len())
                .map(|i| fighter_of(w, book, i, false, None))
                .collect(),
            ..Default::default()
        };
        let by_state = w.own_divs_by_state();
        // own state -> neighbour tag -> their states, from the adjacency the reads gave
        let mut pairs: BTreeMap<(StateId, String), BTreeSet<StateId>> = BTreeMap::new();
        let mut own_states: Vec<StateId> = w.adj.keys().copied().filter(|s| w.is_own(*s)).collect();
        own_states.sort_unstable();
        for o in own_states {
            for t in &w.adj[&o] {
                if w.is_own(*t) {
                    continue;
                }
                let Some(c) = w.controller(*t) else { continue };
                pairs.entry((o, c.to_string())).or_default().insert(*t);
            }
        }
        // border rows that the adjacency did not carry (a border row with no state lists)
        let border_divs: HashMap<&str, (f64, usize)> = w
            .borders
            .iter()
            .filter_map(|b| Some((b.tag.as_str(), (b.their_divs?, b.their_states.len().max(1)))))
            .collect();
        let battles_by_state: HashMap<StateId, Vec<(bool, Option<bool>)>> = {
            let mut h: HashMap<StateId, Vec<(bool, Option<bool>)>> = HashMap::new();
            for b in &w.battles {
                if let Some(s) = b.state {
                    h.entry(s).or_default().push((b.we_attack, b.we_win));
                }
            }
            h
        };
        // how many own segments each enemy state touches: its force is shared among them (it can
        // attack any one of them, not all at once; its concentration on one is the enemy reader's
        // worst case). Counting it whole in each overstated the 1940.08.02 hold need about twofold.
        let mut touch: HashMap<StateId, usize> = HashMap::new();
        for theirs in pairs.values() {
            for t in theirs {
                *touch.entry(*t).or_default() += 1;
            }
        }
        let share = |t: &StateId| 1.0 / touch.get(t).copied().unwrap_or(1).max(1) as f64;
        for ((o, tag), theirs) in pairs {
            let relation = if w.enemies.contains(&tag) {
                Relation::War
            } else if w.hostile.contains(&tag) {
                Relation::Hostile
            } else {
                Relation::Peace
            };
            let theirs: Vec<StateId> = theirs.into_iter().collect();
            // province contacts
            let mut own_p: BTreeSet<ProvId> = BTreeSet::new();
            let mut their_p: BTreeSet<ProvId> = BTreeSet::new();
            let mut rivers: Vec<f64> = Vec::new();
            for pid in w.state_provs.get(&o).into_iter().flatten() {
                let Some(pr) = w.provs.get(pid) else { continue };
                for (n, river) in &pr.neighbours {
                    let Some(np) = w.provs.get(n) else { continue };
                    if theirs.contains(&np.state) {
                        own_p.insert(*pid);
                        their_p.insert(*n);
                        rivers.push(*river);
                    }
                }
            }
            // with no province contact read, an enemy state's frontage is shared among the own
            // segments it touches, as its force is (the recorded Polish hours: border lists pair
            // every own border state with every enemy one, 8 enemy states counted whole on each of
            // 7 segments made a 112-province floor out of a 16-state border)
            let frontage = if their_p.is_empty() {
                p.frontage_default * theirs.iter().map(&share).sum::<f64>().max(1.0)
            } else {
                their_p.len() as f64
            };
            let rear = w
                .state_provs
                .get(&o)
                .and_then(|v| v.iter().find(|x| !own_p.contains(x)).copied())
                .or_else(|| own_p.iter().next().copied());
            // ground across (what an attack meets) and on our side (what a defence has)
            let terrain = mean(their_p.iter().filter_map(|x| {
                let pr = w.provs.get(x)?;
                pr.attack_mod
                    .or_else(|| p.terrain_attack.get(&pr.terrain).copied())
            }))
            .unwrap_or(0.0);
            let own_terrain = mean(own_p.iter().filter_map(|x| {
                let pr = w.provs.get(x)?;
                pr.attack_mod
                    .or_else(|| p.terrain_attack.get(&pr.terrain).copied())
            }))
            .unwrap_or(0.0);
            // the river penalty an attack along the whole segment meets: the mean over contacts
            let river = mean(rivers.iter().copied()).unwrap_or(0.0);
            let enemy_forts = their_p
                .iter()
                .filter_map(|x| w.provs.get(x))
                .map(|x| x.forts)
                .fold(0.0, f64::max);
            let own_forts = own_p
                .iter()
                .filter_map(|x| w.provs.get(x))
                .map(|x| x.forts)
                .fold(0.0, f64::max);
            let own: Vec<usize> = by_state.get(&o).cloned().unwrap_or_default();
            let seen: Vec<f64> = theirs
                .iter()
                .filter_map(|t| Some(w.states.get(t)?.enemy_divs? * share(t)))
                .collect();
            let enemy = if !seen.is_empty() {
                Some(seen.iter().sum::<f64>())
            } else {
                border_divs
                    .get(tag.as_str())
                    .map(|(d, n)| theirs.iter().map(|t| d / *n as f64 * share(t)).sum())
            };
            // the enemy reader's expectation raises what the segment must hold against, never
            // lowers it below what is seen
            let key_here = format!("{o}:{tag}");
            // the enemy reader's worst case counts when it could stand here before our reserve
            // could: the reserve's march (states x hop hours) against the estimate's horizon;
            // with no reserve, the worst case
            let expected: f64 = match w.seg_threat.get(&key_here) {
                Some(&(exp, worst, horizon)) => {
                    let reserve_h = w.reserve_state.and_then(|r| w.reserve_hours(r, o));
                    match reserve_h {
                        Some(t) if t < horizon as f64 => exp,
                        _ => worst,
                    }
                }
                None => theirs.iter().filter_map(|t| w.threat.get(t)).sum(),
            };
            let enemy_seen = enemy;
            // the reader's mean (no concentration): what an attack expects to meet
            let expected_mean: f64 = match w.seg_threat.get(&key_here) {
                Some(&(exp, _, _)) => exp,
                None => theirs.iter().filter_map(|t| w.threat.get(t)).sum(),
            };
            // an attack meets what is seen plus what can reach it before it resolves, bounded
            // (the reader's mean charged every stretch 4.5 to 7.5 times what it saw: 391 of 391
            // live allocations funded nothing); with nothing seen, the reader's mean stands
            let enemy_mean = match enemy_seen {
                Some(seen) => {
                    seen + (expected_mean - seen)
                        .max(0.0)
                        .min(p.reinforce_share * seen.max(1.0))
                }
                None => expected_mean,
            };
            let enemy_attack = if enemy_seen.is_some() || expected_mean > 0.0 {
                Some(enemy_mean)
            } else {
                None
            };
            let enemy = match (enemy, expected > 0.0) {
                (Some(e), true) => Some(e.max(expected)),
                (None, true) => Some(expected),
                (e, false) => e,
            };
            let own_supply = mean(
                own.iter()
                    .filter(|i| w.divs[**i].read)
                    .map(|i| w.divs[*i].supply),
            );
            let air_share = theirs
                .iter()
                .find_map(|t| w.air_share.get(t))
                .or_else(|| w.air_share.get(&o))
                .copied();
            let weather = theirs
                .iter()
                .filter_map(|t| w.weather_attack.get(t))
                .copied()
                .fold(None, |a: Option<f64>, x| Some(a.map_or(x, |a| a.min(x))))
                .or_else(|| w.weather_attack.get(&o).copied())
                .unwrap_or(0.0);
            let planning =
                mean(own.iter().filter_map(|i| w.army_of(*i)).map(|a| a.planning)).unwrap_or(0.0);
            let plan_stands = own
                .iter()
                .filter_map(|i| w.army_of(*i))
                .any(|a| !a.orders.is_empty() && !a.executing);
            let offensive_moving = own
                .iter()
                .filter_map(|i| w.army_of(*i))
                .any(|a| !a.orders.is_empty() && a.executing);
            let att: Vec<Fighter> = own
                .iter()
                .map(|i| fighter_of(w, book, *i, false, Some(tag.as_str())))
                .collect();
            let def: Vec<Fighter> = own
                .iter()
                .map(|i| fighter_of(w, book, *i, true, Some(tag.as_str())))
                .collect();
            let enemy_n = enemy.unwrap_or(0.0).round().max(0.0) as usize;
            let foe = Fighter {
                class: p.enemy_class,
                ..Fighter::infantry()
            };
            let foes = vec![foe; enemy_n];
            let g_att = Ground {
                terrain,
                river,
                forts: enemy_forts,
                planning,
                air_share,
                weather,
                frontage,
                entrenched: p.entrenched,
            };
            let g_def = Ground {
                terrain: own_terrain,
                river,
                forts: own_forts,
                planning: 0.0,
                air_share: air_share.map(|s| 1.0 - s),
                weather,
                frontage,
                entrenched: true,
            };
            // this foe's side value (its war's ended battles; the neutral prior when none)
            let r = &r.for_foe(&w.side, tag.as_str());
            let attack = odds::closed_form(&att, &foes, &g_att, r);
            let mean_n = enemy_mean.round().max(0.0) as usize;
            let attack_mean = if mean_n == enemy_n {
                attack
            } else {
                odds::closed_form(&att, &vec![foe; mean_n], &g_att, r)
            };
            let defend = odds::defence(&foes, &def, &g_def, r);
            // presence in as many contact provinces as the enemy here has divisions to walk in
            // (unread: every contact province, the count against the smaller need)
            let manned = |e: Option<f64>| {
                (p.per_province * e.map_or(frontage, |e| frontage.min(e.ceil().max(1.0)))).ceil()
                    as usize
            };
            let floor = match relation {
                Relation::Peace if enemy.is_none() => 0,
                _ => manned(enemy),
            };
            let by_odds = odds::defenders_needed(
                &foes,
                Fighter::infantry(),
                &g_def,
                r,
                p.hold_confidence,
                96,
            );
            let seen_n = enemy_seen.unwrap_or(0.0).round().max(0.0) as usize;
            let by_odds_seen = if seen_n == enemy_n {
                by_odds
            } else {
                odds::defenders_needed(
                    &vec![foe; seen_n],
                    Fighter::infantry(),
                    &g_def,
                    r,
                    p.hold_confidence,
                    96,
                )
            };
            let need = floor.max(by_odds);
            let need_if_war = need.max(manned(enemy));
            let coverage = if need == 0 || own.len() >= need {
                Coverage::Held
            } else if own.is_empty() {
                Coverage::Empty
            } else {
                Coverage::Thin
            };
            let vp: f64 = theirs
                .iter()
                .filter_map(|t| w.states.get(t))
                .map(|s| s.vp)
                .sum();
            let key = format!("{o}:{tag}");
            let i = m.segments.len();
            m.by_key.insert(key.clone(), i);
            m.by_state.entry(o).or_default().push(i);
            for d in &own {
                m.div_segment.entry(*d).or_insert(i);
            }
            m.segments.push(Segment {
                key,
                own_state: o,
                tag,
                relation,
                enemy_states: theirs.clone(),
                own_provinces: own_p.into_iter().collect(),
                enemy_provinces: their_p.into_iter().collect(),
                rear,
                frontage,
                own_value: att.iter().map(Fighter::value).sum(),
                own,
                enemy,
                enemy_worst: enemy,
                enemy_expected: (w.seg_threat.contains_key(&key_here) || expected_mean > 0.0)
                    .then_some(expected_mean.max(enemy_seen.unwrap_or(0.0))),
                own_terrain,
                enemy_seen,
                enemy_attack,
                terrain,
                river,
                enemy_forts,
                own_forts,
                own_supply,
                enemy_supply: None,
                air_share,
                weather,
                planning,
                plan_stands,
                offensive_moving,
                attack,
                attack_mean,
                defend,
                need,
                need_if_war,
                need_by_odds: by_odds,
                need_by_odds_seen: by_odds_seen.min(by_odds),
                need_by_odds_worst: by_odds,
                enemy_pinned: 0.0,
                relief_days: None,
                need_by_time: None,
                coverage,
                value: vp + theirs.len() as f64,
                battles: theirs
                    .iter()
                    .chain(std::iter::once(&o))
                    .flat_map(|s| battles_by_state.get(s).cloned().unwrap_or_default())
                    .collect(),
            });
        }
        if p.conserve {
            conserve(&mut m, w, book, p, r);
        }
        let mut fronts: BTreeMap<String, Front> = BTreeMap::new();
        for (i, s) in m.segments.iter().enumerate() {
            fronts
                .entry(s.tag.clone())
                .or_insert_with(|| Front {
                    tag: s.tag.clone(),
                    relation: s.relation,
                    segments: Vec::new(),
                })
                .segments
                .push(i);
        }
        m.fronts = fronts.into_values().collect();
        m.signature = m.compute_signature();
        m
    }

    /// What allocation depends on, bucketed so that noise does not count as change: per
    /// segment its key, relation, coverage, own count and the enemy count in steps of 2.
    fn compute_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for s in &self.segments {
            s.key.hash(&mut h);
            (s.relation as u8).hash(&mut h);
            s.coverage.name().hash(&mut h);
            s.own.len().hash(&mut h);
            s.enemy.map(|e| (e / 2.0).round() as i64).hash(&mut h);
        }
        h.finish()
    }

    /// The front has changed materially since `prev` (a segment appeared or went, a coverage
    /// class changed, or a war started or ended).
    pub fn material_change(&self, prev: Option<&FrontModel>) -> bool {
        let Some(prev) = prev else { return true };
        if self.segments.len() != prev.segments.len() {
            return true;
        }
        self.segments.iter().any(|s| match prev.by_key.get(&s.key) {
            None => true,
            Some(&j) => {
                let q = &prev.segments[j];
                q.relation != s.relation || q.coverage != s.coverage
            }
        })
    }

    /// Coverage of every segment against these countries (the declaration rule: the target,
    /// its guarantors and allies), each judged as if at war with us (`need_if_war`): rows of
    /// (segment, coverage, own divisions, need). Empty `tags` = every hostile or at-war segment
    /// as it stands.
    pub fn coverage(&self, tags: &[&str]) -> Vec<(String, Coverage, usize, usize)> {
        self.segments
            .iter()
            .filter(|s| {
                if tags.is_empty() {
                    s.relation != Relation::Peace
                } else {
                    tags.contains(&s.tag.as_str())
                }
            })
            .map(|s| {
                let need = if tags.is_empty() {
                    s.need
                } else {
                    s.need_if_war
                };
                let c = if need == 0 || s.own.len() >= need {
                    Coverage::Held
                } else if s.own.is_empty() {
                    Coverage::Empty
                } else {
                    Coverage::Thin
                };
                (s.key.clone(), c, s.own.len(), need)
            })
            .collect()
    }

    /// The border with these countries as a whole: Held only when every segment is held, Empty
    /// when no own division stands on any, Thin otherwise. No segment: Held (no border).
    pub fn border_coverage(&self, tags: &[&str]) -> Coverage {
        let rows = self.coverage(tags);
        if rows.iter().all(|r| r.1 == Coverage::Held) {
            Coverage::Held
        } else if rows.iter().all(|r| r.2 == 0) {
            Coverage::Empty
        } else {
            Coverage::Thin
        }
    }

    /// Divisions missing to hold the border with these countries.
    pub fn missing(&self, tags: &[&str]) -> usize {
        self.coverage(tags)
            .iter()
            .map(|r| r.3.saturating_sub(r.2))
            .sum()
    }

    pub fn json(&self) -> Value {
        json!({"segments": self.segments.iter().map(Segment::json).collect::<Vec<_>>(),
               "fronts": self.fronts.iter().map(|f| json!({"tag": f.tag, "relation": format!("{:?}", f.relation), "segments": f.segments.len()})).collect::<Vec<_>>()})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::synth;

    fn model(w: &World) -> FrontModel {
        FrontModel::build(
            w,
            &TemplateBook::default(),
            &FrontParams::default(),
            &GroundRules::vanilla(),
        )
    }

    /// The live audit: the enemy reader's mean was 4.5 times what was seen (a Poland bed, median)
    /// and every allocation funded nothing. An attack is sized on what is seen plus the bounded
    /// reinforcement that can reach the stretch; holds keep the expectation.
    #[test]
    fn an_inflated_expectation_does_not_size_the_attack() {
        let mut w = crate::exec_units::synth::line(6, 120, 3.0);
        let (fp, gr) = (FrontParams::default(), GroundRules::vanilla());
        let book = crate::exec_units::world::TemplateBook::default();
        let m0 = FrontModel::build(&w, &book, &fp, &gr);
        for s in &m0.segments {
            w.seg_threat.insert(s.key.clone(), (13.5, 27.0, 168));
        }
        w.reserve_state = None;
        let m = FrontModel::build(&w, &book, &fp, &gr);
        for s in &m.segments {
            let seen = s.enemy_seen.unwrap();
            let want = seen + (13.5 - seen).max(0.0).min(0.5 * seen.max(1.0));
            assert!(
                (s.enemy_attack.unwrap() - want).abs() < 1e-9 && want < 13.5,
                "seen {seen} plus half of it: {} {:?}",
                s.key,
                s.enemy_attack
            );
            // one enemy: the hold is charged what is seen plus its share of the reader's mean
            // unseen force; the worst case stays the concentration the reserve answers
            assert!(
                s.enemy_worst >= Some(27.0),
                "the worst case is kept: {:?}",
                s.enemy_worst
            );
            assert!(
                s.enemy >= Some(seen) && s.enemy < Some(13.5),
                "the hold is charged from the mean: {:?}",
                s.enemy
            );
            assert!(s.attack_mean.p >= s.attack.p, "{}", s.key);
        }
        assert!(
            m.reserve_answer > 0,
            "the concentration is answered by the reserve"
        );
    }
    #[test]
    fn every_border_is_a_segment_and_coverage_follows_the_need() {
        // own states 1, 2; enemy E holds 11 (4 divisions seen), neutral N holds 12
        let w = synth::two_borders(
            &[(1, 6), (2, 0)],
            &[(11, "E", Some(4.0)), (12, "N", None)],
            &[(1, 11), (2, 12), (2, 11)],
        );
        let m = model(&w);
        let keys: Vec<&str> = m.segments.iter().map(|s| s.key.as_str()).collect();
        assert!(
            keys.contains(&"1:E") && keys.contains(&"2:E") && keys.contains(&"2:N"),
            "{keys:?}"
        );
        let s1 = &m.segments[m.by_key["1:E"]];
        let s2 = &m.segments[m.by_key["2:E"]];
        assert_eq!(s1.relation, Relation::War);
        assert_eq!(s2.coverage, Coverage::Empty);
        assert!(s1.need >= 2, "{}", s1.need);
        assert_eq!(m.border_coverage(&["E"]), Coverage::Thin);
        assert!(m.missing(&["E"]) >= s2.need);
        // a peaceful neighbour with nothing seen needs nothing
        assert_eq!(m.segments[m.by_key["2:N"]].coverage, Coverage::Held);
    }

    #[test]
    fn a_guarantor_named_as_hostile_is_covered_before_the_war() {
        let mut w = synth::two_borders(&[(1, 0)], &[(11, "G", Some(3.0))], &[(1, 11)]);
        w.enemies.clear();
        w.hostile.insert("G".into());
        let m = model(&w);
        assert_eq!(m.segments[0].relation, Relation::Hostile);
        assert_eq!(m.border_coverage(&["G"]), Coverage::Empty);
    }

    #[test]
    fn odds_rise_with_force_and_fall_with_rivers() {
        let w = synth::two_borders(
            &[(1, 12), (2, 3)],
            &[(11, "E", Some(3.0))],
            &[(1, 11), (2, 11)],
        );
        let m = model(&w);
        let a = &m.segments[m.by_key["1:E"]];
        let b = &m.segments[m.by_key["2:E"]];
        assert!(a.attack.p > b.attack.p);
        assert!(a.defend.p > b.defend.p);
    }

    #[test]
    fn signature_ignores_noise_and_sees_coverage() {
        let w = synth::two_borders(&[(1, 6)], &[(11, "E", Some(4.0))], &[(1, 11)]);
        let a = model(&w);
        let mut w2 = w.clone();
        w2.states.get_mut(&11).unwrap().enemy_divs = Some(4.4);
        let b = model(&w2);
        assert!(!b.material_change(Some(&a)));
        assert_eq!(a.signature, b.signature);
        let mut w3 = w.clone();
        w3.states.get_mut(&11).unwrap().enemy_divs = Some(30.0);
        // the enemy reader's worst case on a likely attack raises the need, never lowers it
        let mut w4 = w.clone();
        w4.seg_threat.insert("1:E".into(), (10.0, 40.0, 168));
        let m4 = model(&w4);
        let (s0, s4) = (&a.segments[a.by_key["1:E"]], &m4.segments[m4.by_key["1:E"]]);
        assert!(s4.need >= s0.need);
        assert!(
            s4.enemy_worst >= Some(40.0),
            "no reserve: the worst case is the concentration"
        );
        assert!(m4.reserve_answer > 0, "and the reserve answers it");
        // a reserve one state away arrives inside the horizon: the expectation is enough
        w4.reserve_state = Some(2);
        w4.adj.entry(2).or_default().insert(1);
        w4.adj.entry(1).or_default().insert(2);
        let m5 = model(&w4);
        let s5 = &m5.segments[m5.by_key["1:E"]];
        assert!(
            s5.enemy_worst < Some(40.0) && s5.enemy_worst >= Some(10.0),
            "{:?}",
            s5.enemy_worst
        );
        let c = model(&w3);
        assert!(c.material_change(Some(&a)));
    }
}
