//! ONE RULE FOR A REFUSED ORDER IN THE EXECUTOR'S LANES.
//!
//! An order the game refused is never sent again unchanged. Its refusal is classed by cause from
//! the game's answer and the live state the lane read, the order is held with a release condition
//! named in words and read from live state, and it is released the hour that condition reads
//! true: never before, never by a timer alone. The lane is told the cause at once (it chooses
//! something else for the slot, the factory or the operative meanwhile), and a prerequisite that
//! is ours to create (a technology a building needs) is published for the lane that can meet it.
//! A condition that cannot be read is UNKNOWN: the order stays held and the row names it.
//!
//! The planner's ledger (`plan_refusal`) keeps the same rule for the planner's orders; the lanes
//! here used their own "held until the queue (or the researched set) changes" maps, which a moving
//! queue released every hour (514 refused orders of one building whose technology was never
//! researched). They share this one ledger now.

use serde_json::{json, Value};
use std::collections::BTreeMap;

type GameHour = i64;

/// What must read true in live state before a held order may go again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Need {
    /// the technology is researched (ours to create: the research lane can meet it)
    Tech(String),
    /// the country is at war
    AtWar(String),
    /// the object (an operative, a slot, a state) is no longer busy or held by something else
    Free(String),
    /// the named block (an open event, the input in use) reads clear
    Clear(String),
    /// no rule names the prerequisite: the named read must change from the signature it had at
    /// the refusal
    Changed { what: String, sig: u64 },
}

impl Need {
    pub fn words(&self) -> String {
        match self {
            Need::Tech(t) => format!("technology {t} researched"),
            Need::AtWar(c) => format!("{c} at war"),
            Need::Free(o) => format!("{o} free"),
            Need::Clear(b) => format!("{b} clear"),
            Need::Changed { what, .. } => format!("{what} changed"),
        }
    }
}

/// The class of a refusal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    /// a prerequisite is missing (technology, building level, power, manpower, a state not owned,
    /// a country not at war): held until it reads present
    Missing(Need),
    /// a passing block (an open event, the input busy): held until it reads clear
    Blocked(Need),
    /// the order's form was wrong: this exact order never goes again; the decider changes it
    Form(String),
    /// the order cannot be met in this run (already owned, no such object): held for the run
    Impossible(String),
}

impl Cause {
    pub fn class(&self) -> &'static str {
        match self {
            Cause::Missing(_) => "missing_prerequisite",
            Cause::Blocked(_) => "transient_block",
            Cause::Form(_) => "wrong_form",
            Cause::Impossible(_) => "impossible",
        }
    }
    pub fn need(&self) -> Option<&Need> {
        match self {
            Cause::Missing(n) | Cause::Blocked(n) => Some(n),
            _ => None,
        }
    }
    /// The release condition in words.
    pub fn release(&self) -> String {
        match self {
            Cause::Missing(n) | Cause::Blocked(n) => format!("held until {}", n.words()),
            Cause::Form(w) => {
                format!("this form is not sent again ({w}); the decider changes the order")
            }
            Cause::Impossible(w) => format!("held for the run ({w})"),
        }
    }
}

/// The game's or the tool's words that name a class themselves, whatever the live state says.
const BLOCK_WORDS: [&str; 6] = ["event", "input_busy", "busy", "lease", "window", "paused"];
const FORM_WORDS: [&str; 6] = [
    "invalid_arg",
    "invalid_input",
    "bad_arg",
    "malformed",
    "unknown_arg",
    "missing_arg",
];
const IMPOSSIBLE_WORDS: [&str; 6] = [
    "already",
    "no_such",
    "not_found",
    "unknown_technology",
    "not_startable",
    "does_not_exist",
];

/// Classes a refusal: words of the answer that name the class win; otherwise the lane's reading
/// of live state (`lane`: a missing prerequisite, an impossibility it read) stands. Pure.
pub fn classify(code: &str, lane: Cause) -> Cause {
    let c = code.to_ascii_lowercase();
    if FORM_WORDS.iter().any(|w| c.contains(w)) {
        return Cause::Form(code.to_string());
    }
    if IMPOSSIBLE_WORDS.iter().any(|w| c.contains(w)) {
        return Cause::Impossible(code.to_string());
    }
    if BLOCK_WORDS.iter().any(|w| c.contains(w)) && !matches!(lane, Cause::Missing(Need::Free(_))) {
        // the lane's own named object wins when it read it busy (the operative, not the input)
        return Cause::Blocked(Need::Clear(code.to_string()));
    }
    lane
}

/// Live state as the lane read it: whether a need holds now. None: not readable (UNKNOWN: the
/// order stays held and the release row says so).
pub trait Facts {
    fn holds(&self, need: &Need) -> Option<bool>;
}

/// One held order.
#[derive(Clone, Debug)]
pub struct Held {
    pub code: String,
    pub cause: Cause,
    pub at: GameHour,
    pub refusals: u32,
}

/// The lane's held orders and the day's counts.
#[derive(Default, Debug)]
pub struct Refusals {
    held: BTreeMap<String, Held>,
    day: Option<i64>,
    by_cause: BTreeMap<&'static str, u32>,
    released: u32,
    /// orders sent again while held with an unchanged cause: a defect (tests require 0)
    pub resent_unchanged: u32,
    /// the last UNKNOWN reading per key (one row a day, not one an hour)
    unknown_told: BTreeMap<String, i64>,
}

const DAY: GameHour = 24;

impl Refusals {
    /// A refusal of the order `key`: held under its cause; the row tells the lane at once.
    pub fn refuse(
        &mut self,
        by: &str,
        key: &str,
        code: &str,
        cause: Cause,
        hour: GameHour,
    ) -> Value {
        *self.by_cause.entry(cause.class()).or_default() += 1;
        let refusals = self.held.get(key).map_or(0, |h| h.refusals) + 1;
        let row = json!({"kind": "refusal", "by": by, "hour": hour, "chose": {"id": key},
            "inputs": {"answer": code, "cause": cause.class(), "need": cause.need().map(Need::words), "refusals": refusals},
            "why": format!("the game refused it ({code}): {}; {}", cause.class(), cause.release())});
        self.held.insert(
            key.to_string(),
            Held {
                code: code.to_string(),
                cause,
                at: hour,
                refusals,
            },
        );
        row
    }
    pub fn is_held(&self, key: &str) -> bool {
        self.held.contains_key(key)
    }
    pub fn held(&self, key: &str) -> Option<&Held> {
        self.held.get(key)
    }
    pub fn keys(&self) -> impl Iterator<Item = &String> {
        self.held.keys()
    }
    /// Reclasses a held order when a later read names its prerequisite (same refusal, cause now
    /// known); the row says so.
    pub fn reclass(&mut self, by: &str, key: &str, cause: Cause, hour: GameHour) -> Option<Value> {
        let h = self.held.get_mut(key)?;
        if h.cause == cause {
            return None;
        }
        h.cause = cause;
        Some(
            json!({"kind": "refusal", "by": by, "hour": hour, "chose": {"id": key},
            "inputs": {"answer": h.code, "cause": h.cause.class(), "need": h.cause.need().map(Need::words)},
            "why": format!("the refusal's cause read: {}; {}", h.cause.class(), h.cause.release())}),
        )
    }
    /// Guards a send: false (and a counted defect) when `key` is held; the caller must not send.
    pub fn may_send(&mut self, key: &str) -> bool {
        if self.held.contains_key(key) {
            self.resent_unchanged += 1;
            return false;
        }
        true
    }
    /// Releases the held orders whose condition reads true now; UNKNOWN readings keep the hold
    /// and are named once a day.
    pub fn release(&mut self, by: &str, facts: &dyn Facts, hour: GameHour) -> Vec<Value> {
        let mut rows = Vec::new();
        let mut gone = Vec::new();
        for (key, h) in &self.held {
            let Some(need) = h.cause.need() else { continue };
            match facts.holds(need) {
                Some(true) => {
                    gone.push(key.clone());
                    rows.push(
                        json!({"kind": "release", "by": by, "hour": hour, "chose": {"id": key},
                        "inputs": {"cause": h.cause.class(), "need": need.words(), "since": h.at},
                        "why": format!("{} now reads true: the order may go again", need.words())}),
                    );
                }
                Some(false) => {}
                None => {
                    let day = hour.div_euclid(DAY);
                    if self.unknown_told.get(key) != Some(&day) {
                        self.unknown_told.insert(key.clone(), day);
                        rows.push(json!({"kind": "hold", "by": by, "hour": hour, "chose": {"id": key},
                            "inputs": {"cause": h.cause.class(), "need": need.words(), "read": "UNKNOWN"},
                            "why": format!("{} could not be read (UNKNOWN): the order stays held", need.words())}));
                    }
                }
            }
        }
        for key in gone {
            self.held.remove(&key);
            self.unknown_told.remove(&key);
            self.released += 1;
        }
        rows
    }
    /// The technologies held orders wait for: ours to create, published for the research lane.
    pub fn tech_needs(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for (key, h) in &self.held {
            if let Cause::Missing(Need::Tech(t)) = &h.cause {
                if !out.iter().any(|(x, _)| x == t) {
                    out.push((t.clone(), key.clone()));
                }
            }
        }
        out
    }
    /// One row a game day: refusals by cause, releases, held now, unchanged re-sends.
    pub fn daily(&mut self, by: &str, hour: GameHour) -> Option<Value> {
        let day = hour.div_euclid(DAY);
        if self.day == Some(day) {
            return None;
        }
        let first = self.day.is_none();
        self.day = Some(day);
        if first && self.by_cause.is_empty() && self.held.is_empty() {
            return None;
        }
        let mut held: BTreeMap<&'static str, u32> = BTreeMap::new();
        for h in self.held.values() {
            *held.entry(h.cause.class()).or_default() += 1;
        }
        let row = json!({"kind": "refusal_day", "by": by, "hour": hour,
            "inputs": {"refused_by_cause": self.by_cause, "released": self.released, "held_by_cause": held,
                       "resent_unchanged": self.resent_unchanged},
            "why": "refused orders by cause, released when their condition read true, held now"});
        self.by_cause.clear();
        self.released = 0;
        Some(row)
    }
}

#[cfg(test)]
#[path = "exec_refusal_tests.rs"]
mod tests;
