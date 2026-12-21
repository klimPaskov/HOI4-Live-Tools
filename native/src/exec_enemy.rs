//! Reading the enemy.
//!
//! A strong player reads what the opponent is about to do from what is visible and is in place before it
//! happens. This module turns the hour's picture (already the player's view in a campaign: visibility.rs)
//! and a short memory of earlier pictures into:
//!
//! 1. a FORCE estimate per hostile country and per front segment (seen, remembered with its age, the
//!    intelligence ledger's total when read, the unseen remainder, an uncertainty band);
//! 2. INTENTS with a probability, a horizon and the evidence each rests on ([`intent`]);
//! 3. THREAT per segment and per coast over the horizon (expected and worst plausible) and OPPORTUNITY per
//!    segment, in the shape the unit allocator and the declaration rule read;
//! 4. an ASSUMPTION watch ([`watch`]);
//! 5. LEARNING the opponent: calibration, per-opponent tendencies, the store, the AI script priors ([`learn`]).
//!
//! Pure: no tool calls, no clocks, no country, state id or date in code. Everything the picture lacks is
//! named in `Estimate::unread` (never silent).
//! In tests the full picture exists; it is used to score the estimates, never as an input in a campaign.

use crate::exec_core::{extra_key, Picture};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

#[path = "exec_enemy_intent.rs"]
pub mod intent;
#[path = "exec_enemy_learn.rs"]
pub mod learn;
#[cfg(test)]
#[path = "exec_enemy_tests.rs"]
mod tests;
#[path = "exec_enemy_watch.rs"]
pub mod watch;

pub use intent::{Evidence, Intent, IntentKind};

pub type StateId = u32;
pub type Tag = String;
pub type Hour = i64;

/// The extra key the estimate is attached under (the unit layer's World reads `enemy_estimate`).
pub const EXTRA_TOOL: &str = "enemy_estimate";

// ------------------------------------------------------------------------------------------------
// Parameters: every number is a modelling choice with its reason; plan rows `enemy.<name>` override.
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    /// game hours after which a last-seen division counts half (divisions march about a state in two
    /// or three days; after five days a sighting says little about where the division is)
    pub memory_half_life_h: f64,
    /// how long a sighting is kept at all
    pub memory_keep_h: Hour,
    /// with no ledger and no learned prior: the unseen force is this share of what is seen
    /// (the map shows the front; reserves and garrisons stand behind it)
    pub unseen_share: f64,
    /// the band's top with no ledger: this many times the mean (an unread enemy may be much larger)
    pub unknown_hi_factor: f64,
    /// ledger noise at intel 0 (the game shows wider ranges at low intel); at intel 1 it is zero
    pub ledger_noise: f64,
    /// the share of a country's unseen force that can reach one segment within the horizon
    pub reserve_reach: f64,
    /// the worst case: the share of the unseen force the enemy could concentrate on one segment
    pub concentration: f64,
    /// the threat horizon for land segments
    pub horizon_h: Hour,
    /// the horizon of a naval invasion (an invasion plan takes weeks to prepare)
    pub invasion_horizon_h: Hour,
    /// divisions one landing brings when nothing is learned (the base invasion capacity of the defines)
    pub landing_mean: f64,
    /// the worst landing when nothing is learned (landing craft raise the capacity)
    pub landing_hi: f64,
    /// p of a guarantor joining when its guarantee is attacked, before learning
    pub p_guarantor_joins: f64,
    /// p of a faction member answering its call, before learning
    pub p_faction_joins: f64,
    /// intents below this p are not reported
    pub report_p: f64,
    /// an own division counts as this many enemy divisions when the shortfall is computed
    pub own_class: f64,
    /// history kept (pictures)
    pub history_len: usize,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            memory_half_life_h: 120.0,
            memory_keep_h: 24 * 30,
            unseen_share: 0.5,
            unknown_hi_factor: 2.0,
            ledger_noise: 0.5,
            reserve_reach: 0.5,
            concentration: 0.5,
            horizon_h: 168,
            invasion_horizon_h: 720,
            landing_mean: 4.0,
            landing_hi: 10.0,
            p_guarantor_joins: 0.9,
            p_faction_joins: 0.9,
            report_p: 0.05,
            own_class: 1.0,
            history_len: 24 * 14,
        }
    }
}

impl Params {
    pub fn from_plan(plan: &Value) -> Params {
        let mut p = Params::default();
        let e = &plan["enemy"];
        let f = |k: &str, d: f64| e[k].as_f64().unwrap_or(d);
        let h = |k: &str, d: Hour| e[k].as_i64().unwrap_or(d);
        p.memory_half_life_h = f("memory_half_life_h", p.memory_half_life_h);
        p.memory_keep_h = h("memory_keep_h", p.memory_keep_h);
        p.unseen_share = f("unseen_share", p.unseen_share);
        p.unknown_hi_factor = f("unknown_hi_factor", p.unknown_hi_factor);
        p.ledger_noise = f("ledger_noise", p.ledger_noise);
        p.reserve_reach = f("reserve_reach", p.reserve_reach);
        p.concentration = f("concentration", p.concentration);
        p.horizon_h = h("horizon_h", p.horizon_h);
        p.invasion_horizon_h = h("invasion_horizon_h", p.invasion_horizon_h);
        p.landing_mean = f("landing_mean", p.landing_mean);
        p.landing_hi = f("landing_hi", p.landing_hi);
        p.p_guarantor_joins = f("p_guarantor_joins", p.p_guarantor_joins);
        p.p_faction_joins = f("p_faction_joins", p.p_faction_joins);
        p.report_p = f("report_p", p.report_p);
        p.own_class = f("own_class", p.own_class);
        p.history_len = e["history_len"]
            .as_u64()
            .map(|x| x as usize)
            .unwrap_or(p.history_len);
        p
    }
}

// ------------------------------------------------------------------------------------------------
// The view: one tolerant parse of what the picture shows about other countries.
// ------------------------------------------------------------------------------------------------

/// A neighbour border as the wars read gives it (state level).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BorderFact {
    pub tag: Tag,
    pub hostile: bool,
    pub own_states: Vec<StateId>,
    pub their_states: Vec<StateId>,
    /// the neighbour's own divisions in its border states (None: unread)
    pub neighbour_divs: Option<f64>,
    /// every hostile country's divisions in the neighbour's border states (an enemy army standing in a
    /// neutral's land; None: unread)
    pub hostile_divs: Option<f64>,
    pub own_divs: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BattleFact {
    pub state: Option<StateId>,
    pub province: Option<u32>,
    pub we_attack: bool,
    pub enemy_tags: Vec<Tag>,
    pub enemy_engaged: f64,
    pub enemy_reserve: f64,
    pub enemy_org: Option<f64>,
    pub enemy_strength: Option<f64>,
    pub we_win: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AirRegion {
    pub id: i64,
    pub name: String,
    pub enemy: f64,
    pub own: f64,
    /// states of the region when the read gives them
    pub states: Vec<StateId>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeaRegion {
    pub id: i64,
    pub name: String,
    pub enemy: f64,
    pub own: f64,
    pub contested: bool,
}

/// An own coastal state (map files; NEEDS H4 until the bridge serves it).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Coast {
    pub state: StateId,
    pub seas: Vec<i64>,
    pub port: bool,
    pub vp: f64,
}

/// A fleet the player's map shows (NEEDS H2).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FleetSeen {
    pub tag: Tag,
    pub sea: i64,
    pub ships: f64,
    pub capital: f64,
    pub transports: f64,
}

/// The intelligence ledger's army line for one country (NEEDS H1).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ledger {
    pub divisions: f64,
    /// the player's intel level on that country, 0..1
    pub intel: f64,
}

/// A public relation (guarantee, faction, subject, access, pact) between any two countries (NEEDS H3;
/// the own ones come from the diplomacy section).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Relation {
    pub kind: String,
    pub from: Tag,
    pub to: Tag,
}

#[derive(Clone, Debug, Default)]
pub struct View {
    pub hour: Hour,
    pub player: Tag,
    /// at war with us
    pub enemies: BTreeSet<Tag>,
    /// hostile to us (war, occupation of own land)
    pub hostile: BTreeSet<Tag>,
    pub capitulated: BTreeSet<Tag>,
    /// seen enemy divisions per state (any state the map shows divisions in, own ones included)
    pub seen: BTreeMap<StateId, f64>,
    /// states whose enemy count was read this hour (0 seen = none there, not unknown)
    pub observed: BTreeSet<StateId>,
    /// state -> controller, as far as the reads name it
    pub controller: BTreeMap<StateId, Tag>,
    /// state -> owner, as far as the reads name it
    pub owner: BTreeMap<StateId, Tag>,
    /// own-controlled states
    pub own_states: BTreeSet<StateId>,
    /// (own state, foreign state, its controller) contacts
    pub contacts: BTreeSet<(StateId, StateId, Tag)>,
    pub borders: Vec<BorderFact>,
    /// own divisions per own state
    pub own_divs: BTreeMap<StateId, f64>,
    /// own organisation ratio per state (0..1), when read
    pub own_org: BTreeMap<StateId, f64>,
    pub battles: Vec<BattleFact>,
    pub air: Vec<AirRegion>,
    pub seas: Vec<SeaRegion>,
    pub coasts: Vec<Coast>,
    pub fleets: Vec<FleetSeen>,
    pub ledger: BTreeMap<Tag, Ledger>,
    pub relations: BTreeSet<Relation>,
    /// countries the player holds a war goal on
    pub war_goals: BTreeSet<Tag>,
    pub world_tension: Option<f64>,
    pub own_surrender: Option<(f64, f64)>,
    /// enemy surrender progress (and limit) when read
    pub surrender: BTreeMap<Tag, (f64, f64)>,
    /// casualties per enemy country (theirs, ours) when read
    pub casualties: BTreeMap<Tag, (f64, f64)>,
    /// focuses an enemy is seen taking (NEEDS H5)
    pub focus: BTreeMap<Tag, Vec<String>>,
    pub unread: BTreeMap<String, String>,
}

fn sid(v: &Value) -> Option<StateId> {
    v.as_u64()
        .map(|x| x as StateId)
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

fn sids(v: &Value) -> Vec<StateId> {
    v.as_array()
        .map(|a| a.iter().filter_map(sid).collect())
        .unwrap_or_default()
}

fn tag_of(v: &Value) -> Option<Tag> {
    v.as_str()
        .map(str::to_string)
        .or_else(|| v["tag"].as_str().map(str::to_string))
}

fn body_or_extra<'a>(pic: &'a Picture, section: &str, tool: &str) -> Option<&'a Value> {
    pic.get(section).or_else(|| pic.extra(tool, &json!({})))
}

impl View {
    /// One parse of the hour's bodies. Section names are CONTRACT §1's; reads the snapshot lacks come as
    /// extras with empty arguments (NEEDS-FROM-BRIDGE.md names each); an absent read lands in `unread`.
    pub fn from_picture(pic: &Picture) -> View {
        let mut v = View {
            hour: pic.hour,
            ..Default::default()
        };
        if let Some(c) = pic.get("clock") {
            v.player = c["player"]
                .as_str()
                .or(c["tag"].as_str())
                .unwrap_or("")
                .to_string();
        }
        match pic.get("wars") {
            Some(w) => v.read_wars(w),
            None => {
                v.unread
                    .insert("wars".into(), "section absent or in error".into());
            }
        }
        match pic.get("battles") {
            Some(b) => v.read_battles(b),
            None => {
                v.unread
                    .insert("battles".into(), "section absent or in error".into());
            }
        }
        v.read_own(pic);
        match body_or_extra(pic, "air_regions", "hoi4_air_regions") {
            Some(a) if a["air_superiority"].is_array() => v.read_air(a),
            _ => match pic.get("air") {
                Some(a) if a["air_superiority"].is_array() => v.read_air(a),
                _ => {
                    v.unread.insert(
                        "air_regions".into(),
                        "no per-region air superiority read (hoi4_air_regions as an extra)".into(),
                    );
                }
            },
        }
        match pic.get("fleets") {
            Some(f) if f["sea_regions"].is_array() => v.read_seas(f),
            _ => {
                v.unread.insert(
                    "sea_regions".into(),
                    "fleets section without sea_regions".into(),
                );
            }
        }
        match pic.get("diplomacy") {
            Some(d) => v.read_diplomacy(d),
            None => {
                v.unread.insert("diplomacy".into(), "section absent".into());
            }
        }
        if let Some(ws) = pic.get("war_stats") {
            v.read_war_stats(ws);
        }
        // reads the snapshot does not serve yet (NEEDS-FROM-BRIDGE.md H1-H5)
        match pic.extra("hoi4_intel_ledger", &json!({})) {
            Some(l) => v.read_ledger(l),
            None => {
                v.unread.insert(
                    "intel_ledger".into(),
                    "NEEDS H1: no intelligence ledger read".into(),
                );
            }
        }
        match pic.extra("hoi4_enemy_fleets", &json!({})) {
            Some(f) => v.read_fleets(f),
            None => {
                v.unread.insert(
                    "detected_fleets".into(),
                    "NEEDS H2: no detected foreign fleets read".into(),
                );
            }
        }
        match pic.extra("hoi4_public_relations", &json!({})) {
            Some(r) => v.read_relations(r),
            None => {
                v.unread.insert(
                    "public_relations".into(),
                    "NEEDS H3: other countries' guarantees and factions unread (own ones only)"
                        .into(),
                );
            }
        }
        match pic.extra("hoi4_coasts", &json!({})) {
            Some(c) => v.read_coasts(c),
            None => {
                v.unread.insert(
                    "coasts".into(),
                    "NEEDS H4: own coastal states and their sea regions unread".into(),
                );
            }
        }
        match pic.extra("hoi4_foreign_focus", &json!({})) {
            Some(f) => {
                for r in f["countries"].as_array().into_iter().flatten() {
                    if let Some(t) = tag_of(&r["tag"]) {
                        let list = r["focuses"]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(|x| x.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default();
                        v.focus.insert(t, list);
                    }
                }
            }
            None => {
                v.unread.insert(
                    "foreign_focus".into(),
                    "NEEDS H5: visible enemy focus unread".into(),
                );
            }
        }
        v
    }

    fn read_wars(&mut self, w: &Value) {
        if self.player.is_empty() {
            self.player = w["player"].as_str().unwrap_or("").to_string();
        }
        let inner = &w["wars"];
        for t in inner["enemies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(tag_of)
        {
            self.enemies.insert(t);
        }
        for t in inner["capitulated"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(tag_of)
        {
            self.capitulated.insert(t);
        }
        if let Some(s) = inner["own_surrender_progress"].as_f64() {
            let lim = inner["own_surrender_progress_limit"]
                .as_f64()
                .unwrap_or(1.0);
            self.own_surrender = Some((s, lim));
        }
        for (t, row) in w["per_enemy"].as_object().into_iter().flatten() {
            if let Some(s) = row["surrender_progress"].as_f64() {
                let lim = row["surrender_limit"].as_f64().unwrap_or(1.0);
                self.surrender.insert(t.clone(), (s, lim));
            }
        }
        for h in w["hostile_tags"].as_array().into_iter().flatten() {
            if let Some(t) = tag_of(h) {
                self.hostile.insert(t);
            }
        }
        for t in &self.enemies {
            self.hostile.insert(t.clone());
        }
        for b in w["borders"].as_array().into_iter().flatten() {
            let Some(tag) = b["neighbour_tag"].as_str().or(b["tag"].as_str()) else {
                continue;
            };
            let own = {
                let x = sids(&b["own_border_states"]);
                if x.is_empty() {
                    sids(&b["own_states"])
                } else {
                    x
                }
            };
            let theirs = {
                let x = sids(&b["neighbour_states"]);
                if x.is_empty() {
                    sids(&b["their_states"])
                } else {
                    x
                }
            };
            for &o in &own {
                self.own_states.insert(o);
            }
            for &t in &theirs {
                self.controller.entry(t).or_insert_with(|| tag.to_string());
            }
            self.borders.push(BorderFact {
                tag: tag.to_string(),
                hostile: b["hostile"].as_bool().unwrap_or(false),
                own_states: own,
                their_states: theirs,
                neighbour_divs: b["neighbour_divisions_in_border_states"].as_f64(),
                hostile_divs: b["hostile_divisions_in_border_states"].as_f64(),
                own_divs: b["own_divisions_in_border_states"]
                    .as_f64()
                    .or(b["divisions"].as_f64())
                    .unwrap_or(0.0),
            });
        }
        let seen_rows = |row: &Value, v: &mut View| {
            let Some(id) = sid(&row["state_id"]) else {
                return;
            };
            if let Some(n) = row["enemy_divisions"].as_f64() {
                v.observed.insert(id);
                let e = v.seen.entry(id).or_insert(0.0);
                *e = e.max(n);
            }
            if let Some(o) = row["own_divisions"].as_f64() {
                v.own_divs.entry(id).or_insert(o);
            }
            if let Some(o) = row["owner"].as_str() {
                v.owner.insert(id, o.to_string());
            }
        };
        for row in w["enemy_held_adjacent_states"]
            .as_array()
            .into_iter()
            .flatten()
        {
            seen_rows(row, self);
            let Some(id) = sid(&row["state_id"]) else {
                continue;
            };
            let ctrl = row["controller"].as_str().map(str::to_string);
            if let Some(c) = &ctrl {
                self.controller.insert(id, c.clone());
            }
            for o in sids(&row["adjacent_own_states"]) {
                self.own_states.insert(o);
                if let Some(c) = &ctrl {
                    self.contacts.insert((o, id, c.clone()));
                }
            }
        }
        for row in w["threatened_own_states"].as_array().into_iter().flatten() {
            seen_rows(row, self);
            let Some(id) = sid(&row["state_id"]) else {
                continue;
            };
            self.own_states.insert(id);
            if !self.player.is_empty() {
                self.controller.insert(id, self.player.clone());
            }
            let tags: Vec<Tag> = row["hostile_tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(tag_of)
                .collect();
            for h in sids(&row["adjacent_hostile_states"]) {
                let c = self
                    .controller
                    .get(&h)
                    .cloned()
                    .or_else(|| (tags.len() == 1).then(|| tags[0].clone()));
                if let Some(c) = c {
                    self.controller.entry(h).or_insert_with(|| c.clone());
                    self.contacts.insert((id, h, c));
                }
            }
        }
        for row in w["occupied_own_states"].as_array().into_iter().flatten() {
            seen_rows(row, self);
            let Some(id) = sid(&row["state_id"]) else {
                continue;
            };
            if let Some(c) = row["controller"].as_str() {
                self.controller.insert(id, c.to_string());
            }
            if !self.player.is_empty() {
                self.owner.insert(id, self.player.clone());
            }
        }
        if let Some(m) = w["enemy_divisions_by_province"].as_object() {
            for (s, per) in m {
                let Ok(id) = s.parse::<StateId>() else {
                    continue;
                };
                let n: f64 = per
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter_map(|(_, x)| x.as_f64())
                    .sum();
                self.observed.insert(id);
                let e = self.seen.entry(id).or_insert(0.0);
                *e = e.max(n);
            }
        }
        // border rows give contacts at state level when no per-state row names the pair
        let rows_have: BTreeSet<StateId> = self.contacts.iter().map(|c| c.0).collect();
        for b in &self.borders {
            for &o in &b.own_states {
                if rows_have.contains(&o) && b.hostile {
                    continue;
                }
                for &t in &b.their_states {
                    self.contacts.insert((o, t, b.tag.clone()));
                }
            }
        }
    }

    fn read_battles(&mut self, b: &Value) {
        for row in b["list"].as_array().into_iter().flatten() {
            let we_attack = match row["our_side"].as_str().or(row["we"].as_str()) {
                Some("attacker") => true,
                Some("defender") => false,
                _ => continue,
            };
            let theirs = if we_attack {
                &row["defender"]
            } else {
                &row["attacker"]
            };
            let mut tags: Vec<Tag> = theirs["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(tag_of)
                .collect();
            if tags.is_empty() {
                tags = row["enemy"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(tag_of)
                    .collect();
            }
            let winning = row["winning"].as_str();
            self.battles.push(BattleFact {
                state: sid(&row["state"]),
                province: row["province"].as_u64().map(|x| x as u32),
                we_attack,
                enemy_tags: tags,
                enemy_engaged: theirs["engaged"]
                    .as_f64()
                    .or(row["their_engaged"].as_f64())
                    .unwrap_or(0.0),
                enemy_reserve: theirs["reserve"]
                    .as_f64()
                    .or(row["their_reserve"].as_f64())
                    .unwrap_or(0.0),
                enemy_org: theirs["org_engaged_mean"]
                    .as_f64()
                    .or(row["their_org"].as_f64()),
                enemy_strength: theirs["strength_engaged_mean"].as_f64(),
                we_win: winning.map(|w| (w == "attacker") == we_attack),
            });
        }
    }

    fn read_own(&mut self, pic: &Picture) {
        // own divisions per state: the armies section's per-army `states` map, else the supply rows,
        // else what the wars rows said
        let mut by: BTreeMap<StateId, f64> = BTreeMap::new();
        let mut org: BTreeMap<StateId, (f64, f64)> = BTreeMap::new();
        if let Some(a) = pic.get("armies") {
            for army in a["armies"].as_array().into_iter().flatten() {
                for (s, n) in army["states"].as_object().into_iter().flatten() {
                    if let (Ok(id), Some(n)) = (s.parse::<StateId>(), n.as_f64()) {
                        *by.entry(id).or_insert(0.0) += n;
                    }
                }
            }
        }
        if let Some(s) = pic.get("supply") {
            let fill = by.is_empty();
            for d in s["divisions"].as_array().into_iter().flatten() {
                let Some(id) = sid(&d["state_id"]) else {
                    continue;
                };
                if fill {
                    *by.entry(id).or_insert(0.0) += 1.0;
                }
                if let Some(o) = d["organisation_ratio"].as_f64() {
                    let e = org.entry(id).or_insert((0.0, 0.0));
                    e.0 += o.min(1.0);
                    e.1 += 1.0;
                }
            }
        }
        if by.is_empty() {
            if let Some(e) = pic.extra("own_divisions_by_state", &json!({})) {
                for (s, r) in e.as_object().into_iter().flatten() {
                    let Ok(id) = s.parse::<StateId>() else {
                        continue;
                    };
                    let n = r["divisions"].as_f64().or(r.as_f64()).unwrap_or(0.0);
                    by.insert(id, n);
                    if let Some(o) = r["org"].as_f64() {
                        if n > 0.0 {
                            org.insert(id, (o.min(n), n));
                        }
                    }
                }
            }
        }
        if by.is_empty() && self.own_divs.is_empty() {
            self.unread.insert(
                "own_positions".into(),
                "no armies/supply read: own divisions per state from the wars rows only".into(),
            );
        }
        for (s, n) in by {
            self.own_divs.insert(s, n);
        }
        for (s, (sum, n)) in org {
            if n > 0.0 {
                self.own_org.insert(s, sum / n);
            }
        }
    }

    fn read_air(&mut self, a: &Value) {
        for r in a["air_superiority"].as_array().into_iter().flatten() {
            self.air.push(AirRegion {
                id: r["region_id"].as_i64().unwrap_or(-1),
                name: r["name"].as_str().unwrap_or("").to_string(),
                enemy: r["enemy_air_power"].as_f64().unwrap_or(0.0),
                own: r["our_air_power"].as_f64().unwrap_or(0.0),
                states: sids(&r["states"]),
            });
        }
    }

    fn read_seas(&mut self, f: &Value) {
        for r in f["sea_regions"].as_array().into_iter().flatten() {
            self.seas.push(SeaRegion {
                id: r["region_id"].as_i64().unwrap_or(-1),
                name: r["name"].as_str().unwrap_or("").to_string(),
                enemy: r["enemy_side_dominance"].as_f64().unwrap_or(0.0),
                own: r["own_side_dominance"]
                    .as_f64()
                    .or(r["own_dominance"].as_f64())
                    .unwrap_or(0.0),
                contested: r["contested_by_enemy"].as_bool().unwrap_or(false),
            });
        }
    }

    fn read_diplomacy(&mut self, d: &Value) {
        self.world_tension = d["world_tension"]["value"]
            .as_f64()
            .or(d["world_tension"].as_f64());
        let me = self.player.clone();
        for g in d["guarantees_given"].as_array().into_iter().flatten() {
            if let Some(t) = tag_of(&g["to"]).or_else(|| tag_of(&g["with"])) {
                self.relations.insert(Relation {
                    kind: "guarantee".into(),
                    from: me.clone(),
                    to: t,
                });
            }
        }
        for g in d["guarantees_received"].as_array().into_iter().flatten() {
            if let Some(t) = tag_of(&g["from"]).or_else(|| tag_of(&g["with"])) {
                self.relations.insert(Relation {
                    kind: "guarantee".into(),
                    from: t,
                    to: me.clone(),
                });
            }
        }
        for n in d["non_aggression_pacts"].as_array().into_iter().flatten() {
            if let Some(t) = tag_of(&n["with"]) {
                self.relations.insert(Relation {
                    kind: "nap".into(),
                    from: me.clone(),
                    to: t,
                });
            }
        }
        let f = &d["faction"]["faction"];
        if let Some(name) = f["name"].as_str() {
            for m in f["members"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(tag_of)
            {
                self.relations.insert(Relation {
                    kind: format!("faction:{name}"),
                    from: m,
                    to: String::new(),
                });
            }
        }
        for g in d["own_war_goals"].as_array().into_iter().flatten() {
            if let Some(t) = tag_of(&g["target"]) {
                self.war_goals.insert(t);
            }
        }
        if self.own_surrender.is_none() {
            if let Some(s) = d["wars"]["own_surrender_progress"].as_f64() {
                let lim = d["wars"]["own_surrender_progress_limit"]
                    .as_f64()
                    .unwrap_or(1.0);
                self.own_surrender = Some((s, lim));
            }
        }
    }

    fn read_war_stats(&mut self, ws: &Value) {
        let me = self.player.clone();
        for w in ws["wars"].as_array().into_iter().flatten() {
            for r in w["relations"].as_array().into_iter().flatten() {
                let cs: Vec<&Value> = r["countries"].as_array().into_iter().flatten().collect();
                if cs.len() != 2 {
                    continue;
                }
                let (a, b) = (cs[0], cs[1]);
                let (ours, theirs) = if a["tag"].as_str() == Some(me.as_str()) {
                    (a, b)
                } else {
                    (b, a)
                };
                if let Some(t) = theirs["tag"].as_str() {
                    let e = self.casualties.entry(t.to_string()).or_insert((0.0, 0.0));
                    e.0 += theirs["casualties"].as_f64().unwrap_or(0.0);
                    e.1 += ours["casualties"].as_f64().unwrap_or(0.0);
                }
            }
        }
    }

    fn read_ledger(&mut self, l: &Value) {
        for r in l["countries"].as_array().into_iter().flatten() {
            let Some(t) = tag_of(&r["tag"]) else { continue };
            let Some(n) = r["divisions"].as_f64() else {
                continue;
            };
            let intel = r["intel"]["army"]
                .as_f64()
                .or(r["intel"].as_f64())
                .unwrap_or(0.0);
            self.ledger.insert(
                t,
                Ledger {
                    divisions: n,
                    intel: intel.clamp(0.0, 1.0),
                },
            );
        }
    }

    fn read_fleets(&mut self, f: &Value) {
        for r in f["fleets"].as_array().into_iter().flatten() {
            let Some(t) = tag_of(&r["tag"]) else { continue };
            self.fleets.push(FleetSeen {
                tag: t,
                sea: r["sea_region"].as_i64().unwrap_or(-1),
                ships: r["ships"].as_f64().unwrap_or(0.0),
                capital: r["capital_ships"].as_f64().unwrap_or(0.0),
                transports: r["transports"].as_f64().unwrap_or(0.0),
            });
        }
    }

    fn read_relations(&mut self, r: &Value) {
        for x in r["relations"].as_array().into_iter().flatten() {
            let (Some(k), Some(f)) = (x["kind"].as_str(), tag_of(&x["from"])) else {
                continue;
            };
            let to = tag_of(&x["to"]).unwrap_or_default();
            self.relations.insert(Relation {
                kind: k.to_string(),
                from: f,
                to,
            });
        }
    }

    fn read_coasts(&mut self, c: &Value) {
        for r in c["states"].as_array().into_iter().flatten() {
            let Some(s) = sid(&r["state_id"]) else {
                continue;
            };
            // the read lists the player's own coastal states; a lost one carries its controller elsewhere
            self.own_states.insert(s);
            self.coasts.push(Coast {
                state: s,
                seas: r["sea_regions"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_i64).collect())
                    .unwrap_or_default(),
                port: r["port"].as_bool().unwrap_or(false),
                vp: r["victory_points"].as_f64().unwrap_or(0.0),
            });
        }
    }

    pub fn is_own(&self, s: StateId) -> bool {
        match self.controller.get(&s) {
            Some(c) => *c == self.player,
            None => self.own_states.contains(&s),
        }
    }

    pub fn own(&self, s: StateId) -> f64 {
        self.own_divs.get(&s).copied().unwrap_or(0.0)
    }

    /// The countries a relation of `kind` links to `tag` (guarantors of tag: `guarantee` with to = tag).
    pub fn guarantors_of(&self, tag: &str) -> Vec<Tag> {
        self.relations
            .iter()
            .filter(|r| r.kind == "guarantee" && r.to == tag)
            .map(|r| r.from.clone())
            .collect()
    }

    pub fn faction_of(&self, tag: &str) -> Option<String> {
        self.relations
            .iter()
            .find(|r| r.kind.starts_with("faction:") && r.from == tag)
            .map(|r| r.kind.clone())
    }

    pub fn faction_members(&self, faction: &str) -> Vec<Tag> {
        self.relations
            .iter()
            .filter(|r| r.kind == faction)
            .map(|r| r.from.clone())
            .collect()
    }

    /// The tag that holds a foreign state (controller), when named.
    pub fn holder(&self, s: StateId) -> Option<&Tag> {
        self.controller.get(&s)
    }
}

// ------------------------------------------------------------------------------------------------
// Memory: a short history of what was seen (one compact row per picture).
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Obs {
    pub hour: Hour,
    pub seen_by_tag: BTreeMap<Tag, f64>,
    /// seen enemy divisions per state (the states read)
    pub seen: BTreeMap<StateId, f64>,
    /// own states where an enemy attacked us this hour
    pub attacked: BTreeSet<StateId>,
    pub own_states: BTreeSet<StateId>,
    pub enemies: BTreeSet<Tag>,
    pub capitulated: BTreeSet<Tag>,
    pub air_enemy: BTreeMap<i64, f64>,
    pub surrender: BTreeMap<Tag, f64>,
    pub battles_won: (u32, u32),
    pub enemy_org: BTreeMap<Tag, f64>,
    /// hostile-held states we touch (state -> holder)
    pub enemy_held: BTreeMap<StateId, Tag>,
    /// own state -> the hostile tags it touches
    pub contact_tags: BTreeMap<StateId, BTreeSet<Tag>>,
    /// own divisions per own state
    pub own_divs: BTreeMap<StateId, f64>,
    /// enemy tag of each own state an enemy attacked this hour
    pub attacked_by: BTreeMap<StateId, Tag>,
    /// the force reader's mean total per enemy tag this hour (set once the forces are read)
    pub total_by_tag: BTreeMap<Tag, f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Sighting {
    pub tag: Tag,
    pub divs: f64,
    pub hour: Hour,
}

#[derive(Clone, Debug, Default)]
pub struct Memory {
    pub obs: VecDeque<Obs>,
    /// last non-zero sighting per state
    pub last_seen: BTreeMap<StateId, Sighting>,
    /// first hour each intent id crossed p >= 0.5 (reset when it falls back below 0.3)
    pub since: BTreeMap<String, Hour>,
    /// the largest total force seen per tag in this run
    pub max_seen: BTreeMap<Tag, f64>,
}

impl Memory {
    pub fn latest(&self) -> Option<&Obs> {
        self.obs.back()
    }
    /// The observation nearest to `hours` before `now` (None: history too short).
    pub fn ago(&self, now: Hour, hours: Hour) -> Option<&Obs> {
        let want = now - hours;
        self.obs.iter().rev().find(|o| o.hour <= want)
    }
    /// The oldest observation in the window [now - hours, now].
    pub fn oldest_within(&self, now: Hour, hours: Hour) -> Option<&Obs> {
        self.obs.iter().find(|o| o.hour >= now - hours)
    }

    /// What the enemy `tag` adds a day (divisions, net of its losses; never below 0): the force
    /// reader's mean total over the last game day against the first game day the memory holds.
    /// None while the memory spans less than two days or the tag is not read at both ends: a
    /// wait cannot be weighed against an enemy whose growth is unknown.
    pub fn growth(&self, tag: &str) -> Option<(f64, f64)> {
        let (first, last) = (self.obs.front()?.hour, self.obs.back()?.hour);
        if last - first < 2 * 24 {
            return None;
        }
        let mean_in = |from: Hour, to: Hour| -> Option<f64> {
            let xs: Vec<f64> = self
                .obs
                .iter()
                .filter(|o| o.hour >= from && o.hour <= to)
                .filter_map(|o| o.total_by_tag.get(tag).copied())
                .collect();
            (!xs.is_empty()).then(|| xs.iter().sum::<f64>() / xs.len() as f64)
        };
        let (a, b) = (mean_in(first, first + 24)?, mean_in(last - 24, last)?);
        let days = (last - first - 24) as f64 / 24.0;
        Some((((b - a) / days).max(0.0), days))
    }
}

fn tag_for_state(v: &View, s: StateId) -> Option<Tag> {
    if let Some(c) = v.controller.get(&s) {
        if *c != v.player {
            return Some(c.clone());
        }
    }
    // an own state with enemy divisions in it: the single hostile neighbour, if there is one
    let near: BTreeSet<&Tag> = v
        .contacts
        .iter()
        .filter(|c| c.0 == s && v.hostile.contains(&c.2))
        .map(|c| &c.2)
        .collect();
    (near.len() == 1).then(|| near.into_iter().next().unwrap().clone())
}

pub fn observe(v: &View) -> Obs {
    let mut o = Obs {
        hour: v.hour,
        seen: v.seen.clone(),
        own_states: v
            .own_states
            .iter()
            .copied()
            .filter(|s| v.is_own(*s))
            .collect(),
        enemies: v.enemies.clone(),
        capitulated: v.capitulated.clone(),
        ..Default::default()
    };
    for (&s, &n) in &v.seen {
        if let Some(t) = tag_for_state(v, s) {
            if v.hostile.contains(&t) {
                *o.seen_by_tag.entry(t).or_insert(0.0) += n;
            }
        }
    }
    let mut org: BTreeMap<Tag, (f64, f64)> = BTreeMap::new();
    for b in &v.battles {
        if !b.we_attack {
            if let Some(s) = b.state {
                if v.is_own(s) {
                    o.attacked.insert(s);
                    if let Some(t) = b.enemy_tags.first() {
                        o.attacked_by.insert(s, t.clone());
                    }
                }
            }
        }
        if b.we_win == Some(true) {
            o.battles_won.0 += 1;
        }
        o.battles_won.1 += 1;
        if let (Some(x), Some(t)) = (b.enemy_org, b.enemy_tags.first()) {
            let e = org.entry(t.clone()).or_insert((0.0, 0.0));
            e.0 += x;
            e.1 += 1.0;
        }
    }
    o.enemy_org = org.into_iter().map(|(t, (s, n))| (t, s / n)).collect();
    for a in &v.air {
        o.air_enemy.insert(a.id, a.enemy);
    }
    for (t, (s, _)) in &v.surrender {
        o.surrender.insert(t.clone(), *s);
    }
    for (own, theirs, tag) in &v.contacts {
        if v.hostile.contains(tag) && v.is_own(*own) {
            o.contact_tags.entry(*own).or_default().insert(tag.clone());
            if !v.is_own(*theirs) {
                o.enemy_held.insert(*theirs, tag.clone());
            }
        }
    }
    for (s, c) in &v.controller {
        if v.hostile.contains(c) && v.owner.get(s) == Some(&v.player) {
            o.enemy_held.insert(*s, c.clone());
        }
    }
    o.own_divs = v.own_divs.clone();
    o
}

impl Memory {
    pub fn push(&mut self, v: &View, o: Obs, p: &Params) {
        for (&s, &n) in &v.seen {
            if n > 0.0 {
                if let Some(t) = tag_for_state(v, s) {
                    self.last_seen.insert(
                        s,
                        Sighting {
                            tag: t,
                            divs: n,
                            hour: v.hour,
                        },
                    );
                }
            } else {
                self.last_seen.remove(&s);
            }
        }
        // a state read with nothing in it wipes its sighting; one not read keeps it until it is too old
        for s in &v.observed {
            if v.seen.get(s).copied().unwrap_or(0.0) <= 0.0 {
                self.last_seen.remove(s);
            }
        }
        let keep = p.memory_keep_h;
        self.last_seen.retain(|_, x| v.hour - x.hour <= keep);
        for (t, n) in &o.seen_by_tag {
            let e = self.max_seen.entry(t.clone()).or_insert(0.0);
            *e = e.max(*n);
        }
        if self.obs.back().map(|b| b.hour) == Some(o.hour) {
            self.obs.pop_back();
        }
        self.obs.push_back(o);
        while self.obs.len() > p.history_len.max(2) {
            self.obs.pop_front();
        }
    }
}

// ------------------------------------------------------------------------------------------------
// 1. Force
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Band {
    pub lo: f64,
    pub mean: f64,
    pub hi: f64,
}

impl Band {
    fn json(&self) -> Value {
        json!({"lo": r1(self.lo), "mean": r1(self.mean), "hi": r1(self.hi)})
    }
}

fn r1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}
fn r3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnemyForce {
    pub tag: Tag,
    pub seen: f64,
    pub remembered: f64,
    pub ledger_total: Option<f64>,
    pub intel_level: Option<f64>,
    pub unseen: Band,
    pub total: Band,
    pub basis: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SegmentForce {
    pub key: String,
    pub own_state: StateId,
    pub tag: Tag,
    pub relation_war: bool,
    pub enemy_states: Vec<StateId>,
    pub seen: f64,
    pub remembered: f64,
    pub age_h: Option<Hour>,
    pub reserve_share: f64,
    pub band: Band,
    pub own: f64,
    /// a neutral neighbour: hostile divisions standing in its border states (its share for this segment)
    pub foreign: f64,
}

/// What a learned or scripted prior says about a country's size, when the ledger is unread.
pub trait ForcePrior {
    fn total_prior(&self, tag: &str) -> Option<f64>;
}

impl ForcePrior for () {
    fn total_prior(&self, _tag: &str) -> Option<f64> {
        None
    }
}

fn decay(p: &Params, age: Hour) -> f64 {
    0.5f64.powf(age.max(0) as f64 / p.memory_half_life_h.max(1.0))
}

/// Remembered divisions per state: last sightings of states not read now, decayed by age.
pub fn remembered(v: &View, m: &Memory, p: &Params) -> BTreeMap<StateId, (Tag, f64, Hour)> {
    let mut out = BTreeMap::new();
    for (s, x) in &m.last_seen {
        if v.observed.contains(s) {
            continue;
        }
        let age = v.hour - x.hour;
        out.insert(*s, (x.tag.clone(), x.divs * decay(p, age), age));
    }
    out
}

pub fn forces(v: &View, m: &Memory, p: &Params, prior: &dyn ForcePrior) -> Vec<EnemyForce> {
    let rem = remembered(v, m, p);
    let mut seen: BTreeMap<Tag, f64> = BTreeMap::new();
    let mut basis: BTreeMap<Tag, Vec<String>> = BTreeMap::new();
    for (&s, &n) in &v.seen {
        if n <= 0.0 {
            continue;
        }
        if let Some(t) = tag_for_state(v, s) {
            *seen.entry(t.clone()).or_insert(0.0) += n;
            basis.entry(t).or_default().push(format!("seen:{s}={n}"));
        }
    }
    let mut remb: BTreeMap<Tag, f64> = BTreeMap::new();
    for (s, (t, n, age)) in &rem {
        *remb.entry(t.clone()).or_insert(0.0) += n;
        basis
            .entry(t.clone())
            .or_default()
            .push(format!("remembered:{s}={}@{age}h", r1(*n)));
    }
    let mut tags: BTreeSet<Tag> = v.hostile.clone();
    tags.extend(seen.keys().cloned());
    tags.extend(remb.keys().cloned());
    let mut out = Vec::new();
    for t in tags {
        let s = seen.get(&t).copied().unwrap_or(0.0);
        let r = remb.get(&t).copied().unwrap_or(0.0);
        let known = s + r;
        let mut b = basis.remove(&t).unwrap_or_default();
        let (total, ledger_total, intel) = match v.ledger.get(&t) {
            Some(l) => {
                let u = p.ledger_noise * (1.0 - l.intel);
                b.push(format!("ledger:{}@{}", r1(l.divisions), r3(l.intel)));
                let mean = l.divisions.max(known);
                (
                    Band {
                        lo: (l.divisions * (1.0 - u)).max(known),
                        mean,
                        hi: (l.divisions * (1.0 + u)).max(mean),
                    },
                    Some(l.divisions),
                    Some(l.intel),
                )
            }
            None => {
                let pri = prior
                    .total_prior(&t)
                    .or_else(|| m.max_seen.get(&t).copied().filter(|x| *x > known));
                let mean = match pri {
                    Some(x) => {
                        b.push(format!("prior_total:{}", r1(x)));
                        x.max(known)
                    }
                    None => known * (1.0 + p.unseen_share),
                };
                (
                    Band {
                        lo: known,
                        mean,
                        hi: (mean * p.unknown_hi_factor).max(known),
                    },
                    None,
                    None,
                )
            }
        };
        out.push(EnemyForce {
            tag: t,
            seen: s,
            remembered: r,
            ledger_total,
            intel_level: intel,
            unseen: Band {
                lo: (total.lo - known).max(0.0),
                mean: (total.mean - known).max(0.0),
                hi: (total.hi - known).max(0.0),
            },
            total,
            basis: b,
        });
    }
    out
}

/// Segments: every contact of an own state with a foreign country's state, grouped as the front model groups them
/// (own state x tag), hostile or not (the declaration rule asks about peaceful neighbours too).
pub fn segments(v: &View, m: &Memory, p: &Params, forces: &[EnemyForce]) -> Vec<SegmentForce> {
    let rem = remembered(v, m, p);
    let mut groups: BTreeMap<(StateId, Tag), BTreeSet<StateId>> = BTreeMap::new();
    for (o, t, tag) in &v.contacts {
        if *tag == v.player || !v.is_own(*o) {
            continue;
        }
        groups.entry((*o, tag.clone())).or_default().insert(*t);
    }
    // enemy divisions standing in an own state count on every segment of that state
    let mut per_tag: BTreeMap<Tag, usize> = BTreeMap::new();
    for (_, t) in groups.keys() {
        *per_tag.entry(t.clone()).or_insert(0) += 1;
    }
    let fmap: BTreeMap<&Tag, &EnemyForce> = forces.iter().map(|f| (&f.tag, f)).collect();
    let mut out = Vec::new();
    for ((o, tag), theirs) in groups {
        let mut seen = 0.0;
        let mut remd = 0.0;
        let mut age: Option<Hour> = None;
        for s in theirs.iter().chain(std::iter::once(&o)) {
            if let Some(n) = v.seen.get(s) {
                if *s == o && tag_for_state(v, *s).as_ref() != Some(&tag) {
                    continue;
                }
                seen += n;
                if *n > 0.0 {
                    age = Some(0);
                }
            } else if let Some((rt, n, a)) = rem.get(s) {
                if *rt == tag {
                    remd += n;
                    age = Some(age.map_or(*a, |x: Hour| x.min(*a)));
                }
            }
        }
        let war = v.enemies.contains(&tag) || v.hostile.contains(&tag);
        let (share_mean, share_hi) = match fmap.get(&tag) {
            Some(f) => {
                let n = per_tag.get(&tag).copied().unwrap_or(1).max(1) as f64;
                (
                    f.unseen.mean * p.reserve_reach / n,
                    f.unseen.hi * p.concentration,
                )
            }
            None => (0.0, 0.0),
        };
        // a peaceful neighbour's own border force, when no per-state count exists; an enemy army in its land
        let mut foreign = 0.0;
        if let Some(b) = v
            .borders
            .iter()
            .find(|b| b.tag == tag && b.own_states.contains(&o))
        {
            let share = theirs.len() as f64 / b.their_states.len().max(1) as f64;
            if seen == 0.0 && remd == 0.0 {
                if let Some(n) = b.neighbour_divs {
                    seen = n * share;
                }
            }
            if !b.hostile && !war {
                foreign = b.hostile_divs.unwrap_or(0.0) * share.min(1.0);
            }
        }
        let mean = seen + remd + share_mean;
        out.push(SegmentForce {
            key: format!("{o}:{tag}"),
            own_state: o,
            tag,
            relation_war: war,
            enemy_states: theirs.into_iter().collect(),
            seen,
            remembered: remd,
            age_h: age,
            reserve_share: share_mean,
            band: Band {
                lo: seen + 0.5 * remd,
                mean,
                hi: seen + 1.5 * remd + share_hi,
            },
            own: v.own(o),
            foreign,
        });
    }
    out
}

// ------------------------------------------------------------------------------------------------
// 3. Threat and opportunity
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Threat {
    pub key: String,
    pub own_state: StateId,
    pub tags: Vec<Tag>,
    pub horizon_h: Hour,
    pub expected: f64,
    pub worst: f64,
    pub p_attack: f64,
    /// whether `p_attack` may steer a decision (its kind's calibration ranks outcomes); false: read force only
    pub p_trusted: bool,
    pub own: f64,
    pub shortfall: f64,
    pub evidence: Vec<String>,
}

impl Threat {
    pub fn json(&self) -> Value {
        json!({"key": self.key, "own_state": self.own_state, "tags": self.tags, "horizon_h": self.horizon_h,
               "expected": r1(self.expected), "worst": r1(self.worst), "p_attack": r3(self.p_attack), "p_trusted": self.p_trusted,
               "own": self.own, "shortfall": r1(self.shortfall), "evidence": self.evidence})
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Opportunity {
    pub key: String,
    pub own_state: StateId,
    pub tag: Tag,
    pub score: f64,
    pub thin: f64,
    pub reserves_elsewhere: f64,
    pub air_absent: Option<bool>,
    pub enemy_org: Option<f64>,
    pub evidence: Vec<String>,
}

impl Opportunity {
    pub fn json(&self) -> Value {
        json!({"key": self.key, "own_state": self.own_state, "tag": self.tag, "score": r3(self.score),
               "thin": r3(self.thin), "reserves_elsewhere": r3(self.reserves_elsewhere),
               "air_absent": self.air_absent, "enemy_org": self.enemy_org, "evidence": self.evidence})
    }
}

/// Which intent probabilities may steer a decision: only a kind whose stored calibration shows the score
/// ranks outcomes (`learn::Learner::trusted`). Until then consumers read `expected` and `worst` force, and
/// the shortfall is computed from force alone.
pub type Trust<'a> = &'a dyn Fn(IntentKind) -> bool;

/// Threat per land segment over the horizon: `expected` = what can stand against it (seen + remembered +
/// its share of the reserve); `worst` = the band's top (the reserve concentrated). `shortfall` = what the
/// own state lacks: against `expected`, or against `worst` when a TRUSTED attack probability is >= 0.5.
pub fn land_threats(
    segs: &[SegmentForce],
    intents: &[Intent],
    p: &Params,
    trust: Trust,
) -> Vec<Threat> {
    let attack_trusted = trust(IntentKind::Attack);
    let neutral_trusted = trust(IntentKind::ThroughNeutral);
    let pa: BTreeMap<&str, &Intent> = intents
        .iter()
        .filter(|i| i.kind == IntentKind::Attack)
        .map(|i| (i.target.as_str(), i))
        .collect();
    let neutral: BTreeMap<&str, &Intent> = intents
        .iter()
        .filter(|i| i.kind == IntentKind::ThroughNeutral && (!neutral_trusted || i.p >= 0.3))
        .filter_map(|i| Some((i.target.strip_prefix("country:")?, i)))
        .collect();
    let mut out: Vec<Threat> = segs
        .iter()
        .filter(|s| !s.relation_war && s.foreign > 0.0)
        .filter_map(|s| {
            let i = neutral.get(s.tag.as_str())?;
            let worst = s.foreign * (1.0 + p.concentration);
            let against = if neutral_trusted && i.p >= 0.5 {
                worst
            } else {
                s.foreign
            };
            Some(Threat {
                key: s.key.clone(),
                own_state: s.own_state,
                tags: vec![i.actor.clone(), s.tag.clone()],
                horizon_h: i.horizon_h,
                expected: s.foreign,
                worst,
                p_attack: i.p,
                p_trusted: neutral_trusted,
                own: s.own,
                shortfall: (against - s.own * p.own_class).max(0.0),
                evidence: vec![
                    format!("enemy_in_neutral={}", r1(s.foreign)),
                    format!("through_neutral_p={}", r3(i.p)),
                ],
            })
        })
        .collect();
    out.extend(segs.iter().filter(|s| s.relation_war).map(|s| {
        let (p_attack, horizon, mut ev) = match pa.get(s.key.as_str()) {
            Some(i) => (
                i.p,
                i.horizon_h,
                i.evidence
                    .iter()
                    .map(|e| format!("{}={}", e.fact, r3(e.value)))
                    .collect(),
            ),
            None => (0.0, p.horizon_h, Vec::new()),
        };
        ev.insert(
            0,
            format!(
                "seen={} remembered={} reserve={}",
                r1(s.seen),
                r1(s.remembered),
                r1(s.reserve_share)
            ),
        );
        let against = if attack_trusted && p_attack >= 0.5 {
            s.band.hi
        } else {
            s.band.mean
        };
        Threat {
            key: s.key.clone(),
            own_state: s.own_state,
            tags: vec![s.tag.clone()],
            horizon_h: horizon,
            expected: s.band.mean,
            worst: s.band.hi,
            p_attack,
            p_trusted: attack_trusted,
            own: s.own,
            shortfall: (against - s.own * p.own_class).max(0.0),
            evidence: ev,
        }
    }));
    out
}

/// Threat per own coast where enemy sea power or ships are seen. Untrusted: `expected` = one landing scaled
/// by the enemy's dominance share of the adjacent sea (force, not the score); trusted: by the probability.
pub fn coast_threats(
    v: &View,
    intents: &[Intent],
    p: &Params,
    landing: (f64, f64),
    trust: Trust,
) -> Vec<Threat> {
    let trusted = trust(IntentKind::NavalInvasion);
    intents
        .iter()
        .filter(|i| i.kind == IntentKind::NavalInvasion)
        .filter_map(|i| {
            let s: StateId = i.target.strip_prefix("coast:")?.parse().ok()?;
            let own = v.own(s);
            let worst = landing.1;
            let dom = i
                .evidence
                .iter()
                .find(|e| e.fact == "enemy_sea_dominance_share")
                .map(|e| e.value)
                .unwrap_or(0.0);
            let fleets = i
                .evidence
                .iter()
                .any(|e| e.fact == "transports_seen" || e.fact == "enemy_fleet_seen");
            let expected = if trusted {
                i.p * landing.0
            } else {
                landing.0 * dom.max(if fleets { 1.0 } else { 0.0 })
            };
            let against = if trusted && i.p >= 0.5 {
                worst
            } else {
                expected
            };
            Some(Threat {
                key: i.target.clone(),
                own_state: s,
                tags: vec![i.actor.clone()],
                horizon_h: i.horizon_h,
                expected,
                worst,
                p_attack: i.p,
                p_trusted: trusted,
                own,
                shortfall: (against - own * p.own_class).max(0.0),
                evidence: i
                    .evidence
                    .iter()
                    .map(|e| format!("{}={}", e.fact, r3(e.value)))
                    .collect(),
            })
        })
        .collect()
}

/// Opportunity per war segment: the enemy thin opposite us, its force committed on other fronts, its air
/// absent, its divisions worn (organisation in our battles). Score 0..1, each factor named.
pub fn opportunities(
    v: &View,
    m: &Memory,
    segs: &[SegmentForce],
    forces: &[EnemyForce],
) -> Vec<Opportunity> {
    let fmap: BTreeMap<&Tag, &EnemyForce> = forces.iter().map(|f| (&f.tag, f)).collect();
    let org = m.latest().map(|o| o.enemy_org.clone()).unwrap_or_default();
    let air_by_state: BTreeMap<StateId, f64> = v
        .air
        .iter()
        .flat_map(|a| a.states.iter().map(move |s| (*s, a.enemy)))
        .collect();
    let mut out = Vec::new();
    for s in segs.iter().filter(|s| s.relation_war) {
        let enemy = s.band.mean.max(0.1);
        let thin = s.own / enemy;
        let elsewhere = fmap
            .get(&s.tag)
            .map(|f| {
                let tot = f.seen + f.remembered;
                if tot > 0.0 {
                    ((tot - s.seen - s.remembered) / tot).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            })
            .unwrap_or(0.0);
        let air_absent = s
            .enemy_states
            .iter()
            .chain(std::iter::once(&s.own_state))
            .find_map(|x| air_by_state.get(x))
            .map(|e| *e <= 0.0);
        let eo = org.get(&s.tag).copied();
        let mut ev = vec![format!("own={} enemy_mean={}", s.own, r1(s.band.mean))];
        let mut z = -1.5 + 1.2 * thin.min(4.0).ln_1p() + 1.0 * elsewhere;
        ev.push(format!("reserves_elsewhere={}", r3(elsewhere)));
        if air_absent == Some(true) {
            z += 0.5;
            ev.push("enemy_air_absent".into());
        }
        if let Some(o) = eo {
            // organisation in points (0..~80) or as a share: low organisation = worn
            let share = if o > 1.5 { (o / 60.0).min(1.0) } else { o };
            z += 1.0 * (1.0 - share);
            ev.push(format!("enemy_org={}", r3(o)));
        }
        if s.age_h.is_none() && s.seen == 0.0 {
            // nothing seen: an opportunity only as far as the reserve estimate allows
            z -= 0.5;
            ev.push("enemy_unseen".into());
        }
        out.push(Opportunity {
            key: s.key.clone(),
            own_state: s.own_state,
            tag: s.tag.clone(),
            score: intent::sigmoid(z),
            thin,
            reserves_elsewhere: elsewhere,
            air_absent,
            enemy_org: eo,
            evidence: ev,
        });
    }
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

// ------------------------------------------------------------------------------------------------
// The estimate and the reader
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct Estimate {
    pub hour: Hour,
    pub forces: Vec<EnemyForce>,
    pub segments: Vec<SegmentForce>,
    pub threats: Vec<Threat>,
    pub coasts: Vec<Threat>,
    pub opportunities: Vec<Opportunity>,
    pub intents: Vec<Intent>,
    pub unread: BTreeMap<String, String>,
    pub micros: BTreeMap<&'static str, u64>,
    /// per enemy at war: what it adds a day (None: the memory is too short to say)
    pub growth: Vec<Growth>,
}

/// What an enemy at war adds a day, read from the force reader's totals over the memory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Growth {
    pub tag: Tag,
    pub per_day: Option<f64>,
    /// the days the growth was measured over
    pub days: Option<f64>,
    pub faction: Option<String>,
}

impl Estimate {
    /// The threat of every segment of an own state facing any of `tags` (the border rule).
    pub fn border_threat(&self, tags: &[&str]) -> Vec<&Threat> {
        self.threats
            .iter()
            .filter(|t| t.tags.iter().any(|x| tags.contains(&x.as_str())))
            .collect()
    }

    pub fn intent(&self, id: &str) -> Option<&Intent> {
        self.intents.iter().find(|i| i.id == id)
    }

    /// The JSON the core attaches as `enemy_estimate {}` (API.md).
    pub fn json(&self) -> Value {
        let mut states: BTreeMap<StateId, (Tag, f64, f64, f64, Option<Hour>)> = BTreeMap::new();
        for s in &self.segments {
            if !s.relation_war {
                continue;
            }
            // an enemy state's expectation: its own seen/remembered divisions plus the reserve share,
            // taken once per enemy state (not summed over the own states it touches)
            let n = s.enemy_states.len().max(1) as f64;
            for e in &s.enemy_states {
                let x = states
                    .entry(*e)
                    .or_insert((s.tag.clone(), 0.0, 0.0, 0.0, s.age_h));
                x.1 = x.1.max(s.band.mean / n);
                x.2 = x.2.max(s.band.hi / n);
                x.3 = x.3.max(s.seen / n);
            }
        }
        json!({
            "hour": self.hour,
            "states": states.iter().map(|(id, (t, e, w, seen, age))| json!({"state_id": id, "tag": t,
                "expected_divisions": r1(*e), "worst": r1(*w), "seen": r1(*seen), "age_h": age})).collect::<Vec<_>>(),
            "segments": self.threats.iter().map(Threat::json).collect::<Vec<_>>(),
            "coasts": self.coasts.iter().map(Threat::json).collect::<Vec<_>>(),
            "intents": self.intents.iter().map(Intent::json).collect::<Vec<_>>(),
            "opportunities": self.opportunities.iter().take(32).map(Opportunity::json).collect::<Vec<_>>(),
            "forces": self.forces.iter().map(|f| json!({"tag": f.tag, "seen": r1(f.seen),
                "remembered": r1(f.remembered), "ledger": f.ledger_total, "intel": f.intel_level,
                "total": f.total.json(), "unseen": f.unseen.json()})).collect::<Vec<_>>(),
            "growth": self.growth.iter().map(|g| json!({"tag": g.tag, "per_day": g.per_day.map(r1), "days": g.days.map(r1), "faction": g.faction})).collect::<Vec<_>>(),
            "unread": self.unread,
            "micros": self.micros,
        })
    }
}

/// Attach the estimate to the picture as the extra `enemy_estimate {}` (the core does this once per hour,
/// after building the picture and before the lanes run).
pub fn attach(pic: &mut Picture, est: &Estimate) {
    pic.extra
        .insert(extra_key(EXTRA_TOOL, &json!({})), Arc::new(est.json()));
}

/// The reader: holds the memory, the learned store and the script priors; one call per game hour.
pub struct EnemyReader {
    pub params: Params,
    pub memory: Memory,
    pub learn: learn::Learner,
    last_day: Option<Hour>,
    daily: Vec<Intent>,
    daily_opps: Vec<Opportunity>,
    pub last: Option<Arc<Estimate>>,
}

fn micros(t: std::time::Instant) -> u64 {
    t.elapsed().as_micros() as u64
}

impl EnemyReader {
    pub fn new(params: Params, learn: learn::Learner) -> Self {
        EnemyReader {
            params,
            memory: Memory::default(),
            learn,
            last_day: None,
            daily: Vec::new(),
            daily_opps: Vec::new(),
            last: None,
        }
    }

    /// One game hour: the cheap parts every hour (view, memory, force, segments, attack intents, threats);
    /// the rest once a game day (intents of every other kind, opportunities, resolving and recording
    /// predictions for calibration and tendencies).
    pub fn hour(&mut self, pic: &Picture) -> Arc<Estimate> {
        let t0 = std::time::Instant::now();
        let view = View::from_picture(pic);
        let mut mic = BTreeMap::new();
        mic.insert("view", micros(t0));
        let t1 = std::time::Instant::now();
        let obs = observe(&view);
        let p = self.params.clone();
        // events between the previous observation and this one (for learning)
        let events = learn::events(self.memory.latest(), &obs, &view);
        self.memory.push(&view, obs, &p);
        let fs = forces(&view, &self.memory, &p, &self.learn);
        if let Some(o) = self.memory.obs.back_mut() {
            o.total_by_tag = fs.iter().map(|f| (f.tag.clone(), f.total.mean)).collect();
        }
        // what each enemy adds a day while we wait (mobilisation and reinforcement, net of its
        // losses), and the faction it fights with: its allies' growth comes to the same war
        let growth: Vec<Growth> = view
            .enemies
            .iter()
            .map(|t| {
                let g = self.memory.growth(t);
                Growth {
                    tag: t.clone(),
                    per_day: g.map(|x| x.0),
                    days: g.map(|x| x.1),
                    faction: view.faction_of(t),
                }
            })
            .collect();
        let segs = segments(&view, &self.memory, &p, &fs);
        mic.insert("force", micros(t1));
        let t2 = std::time::Instant::now();
        let ctx = intent::Ctx {
            view: &view,
            mem: &self.memory,
            params: &p,
            priors: &self.learn,
        };
        let mut intents = intent::attacks(&ctx, &segs);
        let day = view.hour.div_euclid(24);
        let new_day = self.last_day != Some(day);
        if new_day {
            self.daily = intent::daily(&ctx, &segs, &fs);
            self.daily_opps = opportunities(&view, &self.memory, &segs, &fs);
        }
        intents.extend(self.daily.iter().cloned());
        for i in intents.iter_mut() {
            i.p = self.learn.calibrate(i.kind, i.p_raw);
        }
        intents.retain(|i| i.p >= p.report_p);
        // lead time: the first hour each intent crossed 0.5
        for i in intents.iter_mut() {
            if i.p >= 0.5 {
                let s = *self.memory.since.entry(i.id.clone()).or_insert(view.hour);
                i.since = Some(s);
            }
        }
        let live: BTreeSet<&str> = intents
            .iter()
            .filter(|i| i.p >= 0.3)
            .map(|i| i.id.as_str())
            .collect();
        self.memory.since.retain(|k, _| live.contains(k.as_str()));
        intents.sort_by(|a, b| b.p.partial_cmp(&a.p).unwrap_or(std::cmp::Ordering::Equal));
        mic.insert("intents", micros(t2));
        let t3 = std::time::Instant::now();
        let trust = |k: IntentKind| self.learn.trusted(k);
        let threats = land_threats(&segs, &intents, &p, &trust);
        let landing = self.learn.landing_size(&p);
        let coasts = coast_threats(&view, &intents, &p, landing, &trust);
        mic.insert("threat", micros(t3));
        let t4 = std::time::Instant::now();
        self.learn
            .observe(view.hour, &events, &intents, &segs, new_day);
        mic.insert("learn", micros(t4));
        self.last_day = Some(day);
        mic.insert("total", micros(t0));
        let est = Arc::new(Estimate {
            hour: view.hour,
            forces: fs,
            segments: segs,
            threats,
            coasts,
            opportunities: self.daily_opps.clone(),
            intents,
            unread: view.unread.clone(),
            micros: mic,
            growth,
        });
        self.last = Some(est.clone());
        est
    }

    /// Who joins the war if the player declares on `target` (the declaration rule).
    pub fn joins_if_declared(&self, pic: &Picture, target: &str) -> intent::JoinAnswer {
        let view = View::from_picture(pic);
        intent::joins_if_declared(&view, &self.params, &self.learn, target)
    }
}
