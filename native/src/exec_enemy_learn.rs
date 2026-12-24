//! Piece 5: learning the opponent, across a run and across runs.
//!
//! - **Events** are read from consecutive pictures, only what a player sees: an own state lost (and whether
//!   the enemy touched it by land: else a landing), an attack the enemy started on an own state, a war
//!   begun, a capitulation, a state taken back from an enemy.
//! - **Predictions**: once a game day every intent at p_raw >= 0.02 is logged (one open prediction per id);
//!   it resolves as a hit when its event happens inside its horizon, as a miss when the horizon passes.
//! - **Calibration** per intent kind: reliability bins of p_raw and Platt scaling (a, b) fitted on the kept
//!   samples once there are 30 with both outcomes; `calibrate` applies it (identity before).
//! - **Tendencies** per opponent, from events (not only from predictions): the force ratio and lead time it
//!   attacked at, how often into an empty state, landings on empty or held coasts, joins when an ally is
//!   attacked, who joined whose war, the largest force seen.
//! - **Script priors**: the opponent's AI strategy files (`common/ai_strategy/*.txt` of the loaded install
//!   or mod), read with the testplan Clausewitz reader: per country the `ai_strategy` rules (type, id, value)
//!   that bear on us (invade, conquer, declare_war, prepare_for_war, antagonize, protect, alliance, ...). An
//!   unknown mod opponent starts from its own files and from `default.txt`'s generic rules.
//!
//! Store: `<knowledge dir>/opponents/<ruleset>.json` (format below in `Store`); the per-run prediction log is
//! `RUN/enemy_predictions.jsonl`.

use super::intent::{logit, sigmoid, Intent, IntentKind, KINDS};
use super::{ForcePrior, Hour, Obs, Params, SegmentForce, StateId, Tag, View};
use crate::testplan::cw::{self, Node};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

// ------------------------------------------------------------------------------------------------
// Events
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    StateLost {
        state: StateId,
        to: Tag,
        by_land: bool,
        was_empty: bool,
    },
    Attacked {
        state: StateId,
        by: Tag,
    },
    WarStarted {
        tag: Tag,
    },
    Capitulated {
        tag: Tag,
    },
    StateTaken {
        state: StateId,
        from: Tag,
    },
}

/// Events between the previous observation and this one (the first picture has none).
pub fn events(prev: Option<&Obs>, now: &Obs, v: &View) -> Vec<Event> {
    let Some(prev) = prev else { return Vec::new() };
    let mut out = Vec::new();
    for s in &prev.own_states {
        if let Some(c) = v.controller.get(s) {
            if *c != v.player && v.hostile.contains(c) {
                let by_land = prev
                    .contact_tags
                    .get(s)
                    .map(|t| t.contains(c))
                    .unwrap_or(false);
                let was_empty = prev.own_divs.get(s).copied().unwrap_or(0.0) <= 0.0;
                out.push(Event::StateLost {
                    state: *s,
                    to: c.clone(),
                    by_land,
                    was_empty,
                });
            }
        }
    }
    for (s, t) in &now.attacked_by {
        if !prev.attacked.contains(s) {
            out.push(Event::Attacked {
                state: *s,
                by: t.clone(),
            });
        }
    }
    for t in now.enemies.difference(&prev.enemies) {
        out.push(Event::WarStarted { tag: t.clone() });
    }
    for t in now.capitulated.difference(&prev.capitulated) {
        out.push(Event::Capitulated { tag: t.clone() });
    }
    for (s, t) in &prev.enemy_held {
        if v.is_own(*s) && v.controller.get(s) == Some(&v.player) {
            out.push(Event::StateTaken {
                state: *s,
                from: t.clone(),
            });
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------
// Store
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Calib {
    /// ten bins of p_raw: [predictions, hits]
    pub bins: Vec<[u32; 2]>,
    pub brier_sum: f64,
    pub n: u32,
    /// kept samples (p_raw, outcome) for the fit; the newest 4,000
    pub samples: Vec<(f32, u8)>,
    /// Platt scaling: p = sigmoid(a * logit(p_raw) + b)
    pub platt: Option<(f64, f64)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Attacks {
    pub n: u32,
    pub ratio_sum: f64,
    pub lead_h_sum: f64,
    pub lead_n: u32,
    pub into_empty: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Landings {
    pub n: u32,
    pub on_empty: u32,
    pub on_held: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Joins {
    pub opportunities: u32,
    pub joined: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Tendency {
    pub attacks: Attacks,
    pub landings: Landings,
    pub joins: Joins,
    /// target tag -> runs in which this country joined the war on that target
    pub joined_with: BTreeMap<Tag, u32>,
    /// target tag -> runs in which that target was attacked while this country could join
    pub could_join: BTreeMap<Tag, u32>,
    pub counter_attacks: u32,
    pub states_lost_to_us: u32,
    pub max_seen: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Store {
    pub schema: u32,
    pub ruleset: String,
    pub runs: u32,
    pub updated_hour: Hour,
    pub calibration: BTreeMap<String, Calib>,
    pub opponents: BTreeMap<Tag, Tendency>,
    /// join rates by bond kind ("guarantee", "faction"): [opportunities, joined]
    pub bonds: BTreeMap<String, [u32; 2]>,
    pub script_priors_digest: Option<String>,
}

impl Default for Store {
    fn default() -> Self {
        Store {
            schema: 1,
            ruleset: "vanilla".into(),
            runs: 0,
            updated_hour: 0,
            calibration: BTreeMap::new(),
            opponents: BTreeMap::new(),
            bonds: BTreeMap::new(),
            script_priors_digest: None,
        }
    }
}

/// The store's file for a ruleset (`vanilla` without mods, else a fingerprint of the mod list).
pub fn store_path(knowledge_dir: &Path, ruleset: &str) -> std::path::PathBuf {
    knowledge_dir
        .join("opponents")
        .join(format!("{ruleset}.json"))
}

/// A ruleset name from the loaded mods' names (order-free); `vanilla` for none.
pub fn ruleset_of(mods: &[String]) -> String {
    if mods.is_empty() {
        return "vanilla".into();
    }
    use sha2::{Digest, Sha256};
    let mut m: Vec<&String> = mods.iter().collect();
    m.sort();
    let mut h = Sha256::new();
    for x in m {
        h.update(x.as_bytes());
        h.update([0u8]);
    }
    let d = h.finalize();
    format!(
        "mods-{}",
        d.iter()
            .take(6)
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

impl Store {
    pub fn load(path: &Path) -> Store {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default())?;
        std::fs::rename(tmp, path)
    }
}

impl Calib {
    pub fn add(&mut self, p_raw: f64, hit: bool) {
        if self.bins.len() != 10 {
            self.bins = vec![[0, 0]; 10];
        }
        let b = ((p_raw * 10.0) as usize).min(9);
        self.bins[b][0] += 1;
        if hit {
            self.bins[b][1] += 1;
        }
        let y = if hit { 1.0 } else { 0.0 };
        self.brier_sum += (p_raw - y) * (p_raw - y);
        self.n += 1;
        self.samples.push((p_raw as f32, hit as u8));
        if self.samples.len() > 4000 {
            let cut = self.samples.len() - 4000;
            self.samples.drain(0..cut);
        }
    }

    /// Fit Platt scaling by Newton's method (with a small ridge so a separable set stays finite).
    pub fn fit(&mut self) {
        let n = self.samples.len();
        let pos = self.samples.iter().filter(|s| s.1 == 1).count();
        if n < 30 || pos == 0 || pos == n {
            self.platt = None;
            return;
        }
        let (mut a, mut b) = (1.0f64, 0.0f64);
        let ridge = 1e-3;
        for _ in 0..100 {
            let (mut ga, mut gb, mut haa, mut hab, mut hbb) =
                (ridge * (a - 1.0), ridge * b, ridge, 0.0, ridge);
            for (p, y) in &self.samples {
                let x = logit(*p as f64);
                let q = sigmoid(a * x + b);
                let d = q - *y as f64;
                ga += d * x;
                gb += d;
                let w = q * (1.0 - q);
                haa += w * x * x;
                hab += w * x;
                hbb += w;
            }
            let det = haa * hbb - hab * hab;
            if det.abs() < 1e-12 {
                break;
            }
            // damped Newton: a step never moves a parameter by more than one unit
            let da = ((hbb * ga - hab * gb) / det).clamp(-1.0, 1.0);
            let db = ((haa * gb - hab * ga) / det).clamp(-1.0, 1.0);
            a -= da;
            b -= db;
            if da.abs() + db.abs() < 1e-9 {
                break;
            }
        }
        if !a.is_finite() || !b.is_finite() {
            self.platt = None;
            return;
        }
        // a slope below zero would invert the reader's ranking: no information left, keep the base rate
        self.platt = Some((a.clamp(0.0, 5.0), b.clamp(-10.0, 10.0)));
    }

    pub fn reliability(&self) -> Vec<Value> {
        self.bins
            .iter()
            .enumerate()
            .filter(|(_, b)| b[0] > 0)
            .map(|(i, b)| json!({"p": format!("{:.1}-{:.1}", i as f64 / 10.0, (i + 1) as f64 / 10.0),
                                  "n": b[0], "hit_rate": (b[1] as f64 / b[0] as f64 * 1000.0).round() / 1000.0}))
            .collect()
    }

    pub fn brier(&self) -> Option<f64> {
        (self.n > 0).then_some(self.brier_sum / self.n as f64)
    }
}

// ------------------------------------------------------------------------------------------------
// AI script priors
// ------------------------------------------------------------------------------------------------

/// The `ai_strategy` types that say something about an opponent's moves toward others.
/// the Platt slope below which a calibration carries no ranking information and is not applied
pub const MIN_INFORMATIVE_SLOPE: f64 = 0.2;
/// resolved predictions a kind needs before its probability may steer a decision
pub const MIN_TRUST_N: u32 = 100;

pub const SCRIPT_TYPES: [&str; 16] = [
    "invade",
    "conquer",
    "declare_war",
    "prepare_for_war",
    "antagonize",
    "protect",
    "alliance",
    "befriend",
    "support",
    "ignore",
    "front_control",
    "area_priority",
    "naval_invasion_focus",
    "invasion_unit_request",
    "dont_join_wars_with",
    "force_defend_ally_borders",
];

#[derive(Clone, Debug, PartialEq)]
pub struct ScriptRule {
    /// the strategy block's name in the file
    pub block: String,
    pub kind: String,
    pub id: String,
    pub value: f64,
    /// the block has an `enable` condition the reader does not evaluate (it may need hidden state)
    pub conditional: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptPriors {
    /// country tag (from `allowed`) -> rules; "*" = no `allowed` (applies to every country)
    pub by_tag: BTreeMap<Tag, Vec<ScriptRule>>,
    pub files: usize,
    pub digest: Option<String>,
}

fn allowed_tags(nodes: &[Node], out: &mut BTreeSet<Tag>) {
    for n in nodes {
        match n.key.as_str() {
            "original_tag" | "tag" => {
                if let Some(s) = n.str() {
                    out.insert(s.to_string());
                }
            }
            "NOT" => {}
            _ => allowed_tags(n.block(), out),
        }
    }
}

impl ScriptPriors {
    /// Parse one file's text (testable without an install).
    pub fn add_text(&mut self, text: &str) {
        for top in cw::parse(text) {
            if !top.is_block() {
                continue;
            }
            let body = top.block();
            let mut tags = BTreeSet::new();
            if let Some(a) = cw::get(body, "allowed") {
                allowed_tags(a.block(), &mut tags);
            }
            let conditional = cw::get(body, "enable")
                .map(|e| cw::to_text(e.block()).trim() != "always = yes")
                .unwrap_or(false);
            let mut rules = Vec::new();
            for s in body.iter().filter(|n| n.key == "ai_strategy") {
                let b = s.block();
                let (Some(kind), Some(id)) = (cw::get_str(b, "type"), cw::get_str(b, "id")) else {
                    continue;
                };
                if !SCRIPT_TYPES.contains(&kind) {
                    continue;
                }
                let value = cw::get_str(b, "value")
                    .and_then(|x| x.parse::<f64>().ok())
                    .unwrap_or(0.0);
                rules.push(ScriptRule {
                    block: top.key.clone(),
                    kind: kind.to_string(),
                    id: id.to_string(),
                    value,
                    conditional,
                });
            }
            if rules.is_empty() {
                continue;
            }
            if tags.is_empty() {
                tags.insert("*".to_string());
            }
            for t in tags {
                self.by_tag
                    .entry(t)
                    .or_default()
                    .extend(rules.iter().cloned());
            }
        }
    }

    /// Read `<game or mod root>/common/ai_strategy/*.txt` (the files the game loads; a mod's replace or add).
    pub fn from_roots(roots: &[&Path]) -> ScriptPriors {
        use sha2::{Digest, Sha256};
        let mut s = ScriptPriors::default();
        let mut h = Sha256::new();
        let mut by_name: BTreeMap<String, std::path::PathBuf> = BTreeMap::new();
        for r in roots {
            let dir = r.join("common").join("ai_strategy");
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) == Some("txt") {
                    // a later root (a mod) replaces a file of the same name
                    by_name.insert(e.file_name().to_string_lossy().to_string(), p);
                }
            }
        }
        for (_, p) in by_name {
            if let Ok(b) = std::fs::read(&p) {
                h.update(&b);
                s.add_text(&String::from_utf8_lossy(&b));
                s.files += 1;
            }
        }
        if s.files > 0 {
            s.digest = Some(
                h.finalize()
                    .iter()
                    .take(8)
                    .map(|b| format!("{b:02x}"))
                    .collect(),
            );
        }
        s
    }

    fn rules(&self, tag: &str) -> impl Iterator<Item = &ScriptRule> {
        self.by_tag
            .get(tag)
            .into_iter()
            .flatten()
            .chain(self.by_tag.get("*").into_iter().flatten())
    }

    /// Sum of the values of `tag`'s rules of `kinds` aimed at `target` (unconditional rules count fully,
    /// conditional ones half: the condition may not hold).
    pub fn toward(&self, tag: &str, kinds: &[&str], target: &str) -> f64 {
        self.rules(tag)
            .filter(|r| kinds.contains(&r.kind.as_str()) && r.id == target)
            .map(|r| {
                if r.conditional {
                    r.value * 0.5
                } else {
                    r.value
                }
            })
            .sum()
    }
}

// ------------------------------------------------------------------------------------------------
// The learner
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Pending {
    pub id: String,
    pub kind: IntentKind,
    pub actor: Tag,
    pub target: String,
    pub p_raw: f64,
    pub p: f64,
    pub made: Hour,
    pub horizon: Hour,
    pub states: Vec<StateId>,
    pub taken: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub id: String,
    pub kind: IntentKind,
    pub p_raw: f64,
    pub p: f64,
    pub made: Hour,
    pub resolved: Hour,
    pub hit: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Learner {
    pub store: Store,
    pub scripts: ScriptPriors,
    pub pending: Vec<Pending>,
    /// resolutions of this run (the caller appends them to RUN/enemy_predictions.jsonl)
    pub resolved: Vec<Resolved>,
    /// tendencies seen this run (merged into the store at `end_run`)
    pub run: BTreeMap<Tag, Tendency>,
    pub events_seen: Vec<(Hour, Event)>,
    /// first hour an attack intent on each segment stood at p >= 0.5 (for lead times)
    warned: BTreeMap<String, Hour>,
}

impl ForcePrior for Learner {
    fn total_prior(&self, tag: &str) -> Option<f64> {
        self.store
            .opponents
            .get(tag)
            .map(|t| t.max_seen)
            .filter(|x| *x > 0.0)
    }
}

impl Learner {
    pub fn new(store: Store, scripts: ScriptPriors) -> Learner {
        Learner {
            store,
            scripts,
            ..Default::default()
        }
    }

    /// A merged tendency (store + this run) for an opponent.
    pub fn tendency(&self, tag: &str) -> Option<Tendency> {
        let a = self.store.opponents.get(tag);
        let b = self.run.get(tag);
        match (a, b) {
            (None, None) => None,
            (Some(x), None) => Some(x.clone()),
            (None, Some(y)) => Some(y.clone()),
            (Some(x), Some(y)) => Some(merge(x, y)),
        }
    }

    pub fn calibrate(&self, kind: IntentKind, p_raw: f64) -> f64 {
        // a fit whose slope is near zero says the score does not rank outcomes (a recorded campaign, attack: slope 0):
        // applying it would flatten every warning to the base rate, so the raw score stands and the
        // calibration table reports the defect instead
        match self
            .store
            .calibration
            .get(kind.name())
            .and_then(|c| c.platt)
        {
            Some((a, b)) if a >= MIN_INFORMATIVE_SLOPE => sigmoid(a * logit(p_raw) + b),
            _ => p_raw,
        }
    }

    /// Whether a kind's probability may steer decisions: its stored calibration has enough resolved
    /// predictions and a slope that ranks outcomes. Until then the estimate's consumers read force only.
    pub fn trusted(&self, kind: IntentKind) -> bool {
        self.store.calibration.get(kind.name()).is_some_and(|c| {
            c.n >= MIN_TRUST_N && c.platt.is_some_and(|(a, _)| a >= MIN_INFORMATIVE_SLOPE)
        })
    }

    pub fn join_rate(&self, bond: &str) -> Option<f64> {
        self.store
            .bonds
            .get(bond)
            .filter(|b| b[0] >= 3)
            .map(|b| b[1] as f64 / b[0] as f64)
    }

    pub fn landing_size(&self, p: &Params) -> (f64, f64) {
        (p.landing_mean, p.landing_hi)
    }

    pub fn script_toward(&self, tag: &str, kinds: &[&str], target: &str) -> f64 {
        self.scripts.toward(tag, kinds, target)
    }

    /// Countries whose script has a hostile rule aimed at `target`.
    pub fn scripted_against(&self, target: &str) -> Vec<Tag> {
        let hostile = [
            "declare_war",
            "prepare_for_war",
            "antagonize",
            "conquer",
            "invade",
        ];
        self.scripts
            .by_tag
            .iter()
            .filter(|(t, rs)| {
                t.as_str() != "*"
                    && rs.iter().any(|r| {
                        r.id == target && hostile.contains(&r.kind.as_str()) && r.value > 0.0
                    })
            })
            .map(|(t, _)| t.clone())
            .collect()
    }

    /// Countries whose script protects or allies with `target` (value summed).
    pub fn scripts_protecting(&self, target: &str) -> Vec<(Tag, f64)> {
        self.scripts
            .by_tag
            .keys()
            .filter(|t| t.as_str() != "*")
            .map(|t| {
                (
                    t.clone(),
                    self.scripts.toward(t, &["protect", "alliance"], target),
                )
            })
            .filter(|(_, v)| *v > 0.0)
            .collect()
    }

    /// (tag, runs it joined target's war, runs it could have)
    pub fn joined_with(&self, target: &str) -> Vec<(Tag, u32, u32)> {
        let mut out = Vec::new();
        for (t, x) in &self.store.opponents {
            if let Some(n) = x.joined_with.get(target) {
                out.push((
                    t.clone(),
                    *n,
                    x.could_join.get(target).copied().unwrap_or(*n).max(*n),
                ));
            }
        }
        out
    }

    fn tend(&mut self, tag: &str) -> &mut Tendency {
        self.run.entry(tag.to_string()).or_default()
    }

    /// One hour: events update the tendencies and resolve predictions; on a new day the intents are logged.
    pub fn observe(
        &mut self,
        hour: Hour,
        events: &[Event],
        intents: &[Intent],
        segs: &[SegmentForce],
        new_day: bool,
    ) {
        let seg: BTreeMap<(StateId, &str), &SegmentForce> = segs
            .iter()
            .map(|s| ((s.own_state, s.tag.as_str()), s))
            .collect();
        // attack warnings for lead times
        for i in intents.iter().filter(|i| i.kind == IntentKind::Attack) {
            if i.p >= 0.5 {
                self.warned.entry(i.target.clone()).or_insert(hour);
            } else if i.p < 0.3 {
                self.warned.remove(&i.target);
            }
        }
        let started: Vec<Tag> = events
            .iter()
            .filter_map(|e| {
                if let Event::WarStarted { tag } = e {
                    Some(tag.clone())
                } else {
                    None
                }
            })
            .collect();
        for e in events {
            self.events_seen.push((hour, e.clone()));
            match e {
                Event::Attacked { state, by }
                | Event::StateLost {
                    state,
                    to: by,
                    by_land: true,
                    ..
                } => {
                    let (ratio, seg_empty) = seg
                        .get(&(*state, by.as_str()))
                        .map(|s| {
                            (
                                ((s.seen + 0.5 * s.remembered) + 0.5) / (s.own + 0.5),
                                s.own <= 0.0,
                            )
                        })
                        .unwrap_or((1.0, false));
                    // a lost state is no longer a segment of ours: the event carries whether it stood empty
                    let empty = match e {
                        Event::StateLost { was_empty, .. } => *was_empty,
                        _ => seg_empty,
                    };
                    let lead = self
                        .warned
                        .get(&format!("{state}:{by}"))
                        .map(|w| (hour - w) as f64);
                    let t = self.tend(by);
                    t.attacks.n += 1;
                    t.attacks.ratio_sum += ratio.min(20.0);
                    if empty {
                        t.attacks.into_empty += 1;
                    }
                    if let Some(l) = lead {
                        t.attacks.lead_h_sum += l;
                        t.attacks.lead_n += 1;
                    }
                }
                Event::StateLost {
                    to,
                    by_land: false,
                    was_empty,
                    ..
                } => {
                    let t = self.tend(to);
                    t.landings.n += 1;
                    if *was_empty {
                        t.landings.on_empty += 1;
                    } else {
                        t.landings.on_held += 1;
                    }
                }
                Event::StateTaken { from, .. } => {
                    self.tend(from).states_lost_to_us += 1;
                }
                _ => {}
            }
        }
        // joins: several wars begun in one hour = a target and those who came in with it
        if started.len() > 1 {
            let primary = started[0].clone();
            for t in started.iter().skip(1) {
                let x = self.tend(t);
                *x.joined_with.entry(primary.clone()).or_insert(0) += 1;
                *x.could_join.entry(primary.clone()).or_insert(0) += 1;
                x.joins.joined += 1;
                x.joins.opportunities += 1;
            }
        }
        for s in segs {
            let x = s.seen + s.remembered;
            if x > 0.0 && s.relation_war {
                let t = self.tend(&s.tag);
                t.max_seen = t.max_seen.max(x);
            }
        }
        self.resolve(hour, events);
        if new_day {
            for i in intents.iter().filter(|i| i.p_raw >= 0.02) {
                if self.pending.iter().any(|p| p.id == i.id) {
                    continue;
                }
                self.pending.push(Pending {
                    id: i.id.clone(),
                    kind: i.kind,
                    actor: i.actor.clone(),
                    target: i.target.clone(),
                    p_raw: i.p_raw,
                    p: i.p,
                    made: hour,
                    horizon: i.horizon_h,
                    states: i.states.clone(),
                    taken: 0,
                });
            }
        }
    }

    fn resolve(&mut self, hour: Hour, events: &[Event]) {
        let mut keep = Vec::new();
        let pend = std::mem::take(&mut self.pending);
        for mut p in pend {
            let hit = events.iter().any(|e| matches(&mut p, e));
            if hit || hour > p.made + p.horizon {
                let c = self
                    .store
                    .calibration
                    .entry(p.kind.name().to_string())
                    .or_default();
                c.add(p.p_raw, hit);
                self.resolved.push(Resolved {
                    id: p.id.clone(),
                    kind: p.kind,
                    p_raw: p.p_raw,
                    p: p.p,
                    made: p.made,
                    resolved: hour,
                    hit,
                });
            } else {
                keep.push(p);
            }
        }
        self.pending = keep;
    }

    /// End of a run: fold this run's tendencies into the store, refit the calibration, count the run.
    pub fn end_run(&mut self, hour: Hour) {
        let run = std::mem::take(&mut self.run);
        for (t, x) in run {
            let cur = self.store.opponents.remove(&t).unwrap_or_default();
            self.store.opponents.insert(t, merge(&cur, &x));
        }
        for k in KINDS {
            if let Some(c) = self.store.calibration.get_mut(k.name()) {
                c.fit();
            }
        }
        self.store.runs += 1;
        self.store.updated_hour = hour;
        self.store.script_priors_digest = self.scripts.digest.clone();
    }

    /// The calibration table of every kind (for the post-mortem and the score).
    pub fn calibration_json(&self) -> Value {
        let mut m = serde_json::Map::new();
        for (k, c) in &self.store.calibration {
            m.insert(
                k.clone(),
                json!({"n": c.n, "brier": c.brier(), "platt": c.platt, "bins": c.reliability()}),
            );
        }
        Value::Object(m)
    }

    /// Prediction log rows for RUN/enemy_predictions.jsonl.
    pub fn drain_log(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.resolved)
            .into_iter()
            .map(|r| json!({"id": r.id, "kind": r.kind.name(), "p": r.p, "p_raw": r.p_raw, "made": r.made,
                            "resolved": r.resolved, "outcome": r.hit}))
            .collect()
    }
}

fn matches(p: &mut Pending, e: &Event) -> bool {
    let target_tag = p.target.strip_prefix("country:");
    match (p.kind, e) {
        (IntentKind::Attack, Event::Attacked { state, .. })
        | (IntentKind::Attack, Event::StateLost { state, .. }) => p.states.contains(state),
        (
            IntentKind::NavalInvasion,
            Event::StateLost {
                state,
                by_land: false,
                ..
            },
        ) => p.states.contains(state),
        (IntentKind::Declare | IntentKind::Join, Event::WarStarted { tag }) => {
            Some(tag.as_str()) == target_tag
        }
        (IntentKind::ThroughNeutral, Event::Attacked { state, .. })
        | (IntentKind::ThroughNeutral, Event::StateLost { state, .. }) => p.states.contains(state),
        (IntentKind::CounterAttack, Event::Attacked { state, .. })
        | (IntentKind::CounterAttack, Event::StateLost { state, .. }) => p.states.contains(state),
        (IntentKind::Collapse, Event::Capitulated { tag })
        | (IntentKind::Capitulation, Event::Capitulated { tag }) => {
            Some(tag.as_str()) == target_tag
        }
        (IntentKind::Collapse, Event::StateTaken { from, .. }) => {
            if Some(from.as_str()) == target_tag {
                p.taken += 1;
            }
            p.taken >= 3
        }
        _ => false,
    }
}

fn merge(a: &Tendency, b: &Tendency) -> Tendency {
    let mut m = a.clone();
    m.attacks.n += b.attacks.n;
    m.attacks.ratio_sum += b.attacks.ratio_sum;
    m.attacks.lead_h_sum += b.attacks.lead_h_sum;
    m.attacks.lead_n += b.attacks.lead_n;
    m.attacks.into_empty += b.attacks.into_empty;
    m.landings.n += b.landings.n;
    m.landings.on_empty += b.landings.on_empty;
    m.landings.on_held += b.landings.on_held;
    m.joins.opportunities += b.joins.opportunities;
    m.joins.joined += b.joins.joined;
    for (k, v) in &b.joined_with {
        *m.joined_with.entry(k.clone()).or_insert(0) += v;
    }
    for (k, v) in &b.could_join {
        *m.could_join.entry(k.clone()).or_insert(0) += v;
    }
    m.counter_attacks += b.counter_attacks;
    m.states_lost_to_us += b.states_lost_to_us;
    m.max_seen = m.max_seen.max(b.max_seen);
    m
}
