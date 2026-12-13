//! The executor core interface, DRAFT 0 of seat C (W/c10/perf/CONTRACT.md, "executor core
//! interface", 13 Dec 17:50), mirrored here so the unit layer builds before `exec_core.rs` lands.
//! When it lands this file becomes `pub use crate::exec_core::{...}` plus the two helpers at the
//! end (`extra_key`, `Picture::body`), which are thin reads over the same fields.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::Value;

/// `date_raw` of the image: hours since the game's epoch.
pub type GameHour = i64;
pub const DAY: GameHour = 24;

/// One section of the snapshot (CONTRACT section 1).
#[derive(Clone, Debug, Default)]
pub struct Section {
    pub counter: u64,
    pub body: Arc<Value>,
    pub error: Option<String>,
}

/// One immutable picture per game hour.
#[derive(Clone, Debug, Default)]
pub struct Picture {
    pub hour: GameHour,
    pub generation: u64,
    pub sections: BTreeMap<String, Section>,
    pub changed: BTreeSet<String>,
    /// declared extra reads, keyed by [`extra_key`]
    pub extra: BTreeMap<String, Arc<Value>>,
    pub age_ms: u64,
}

/// How the next picture shows an order applied.
#[derive(Clone, Debug, PartialEq)]
pub struct Expect {
    pub section: String,
    pub path: String,
    pub test: String,
}

/// One order (CONTRACT: exactly a typed tool and its arguments).
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub id: String,
    pub lane: &'static str,
    pub tool: String,
    pub args: Value,
    pub objects: Vec<String>,
    pub cause: String,
    pub value: f64,
    pub expect: Option<Expect>,
    pub undoes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OutcomeResult {
    /// not sent this hour (another order on the object won, or the batch was cut): may go again
    Deferred(String),
    Applied,
    Refused(String),
    Diverged(String),
    Pending,
}

/// The result of one of this lane's orders since its last turn.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub id: String,
    pub result: OutcomeResult,
}

/// The key of a declared extra read: the tool and its arguments as compact JSON.
pub fn extra_key(tool: &str, args: &Value) -> String {
    format!("{tool} {args}")
}

impl Picture {
    /// The body of a section without an error.
    pub fn body(&self, name: &str) -> Option<&Value> {
        self.sections
            .get(name)
            .filter(|s| s.error.is_none())
            .map(|s| s.body.as_ref())
    }

    /// The body of a declared extra read.
    pub fn extra_body(&self, tool: &str, args: &Value) -> Option<&Value> {
        self.extra.get(&extra_key(tool, args)).map(|b| b.as_ref())
    }

    /// The first extra read of this tool, whatever its arguments (map facts asked once per run).
    pub fn extra_of(&self, tool: &str) -> impl Iterator<Item = &Value> {
        let prefix = format!("{tool} ");
        self.extra
            .iter()
            .filter(move |(k, _)| k.starts_with(&prefix))
            .map(|(_, v)| v.as_ref())
    }

    /// A picture from plain bodies (tests, replays, the fallback builder).
    pub fn from_bodies(hour: GameHour, sections: &[(&'static str, Value)], extra: &[(&str, Value, Value)]) -> Picture {
        let mut p = Picture {
            hour,
            ..Default::default()
        };
        for (n, b) in sections {
            p.sections.insert(
                n.to_string(),
                Section {
                    counter: 1,
                    body: Arc::new(b.clone()),
                    error: None,
                },
            );
            p.changed.insert(n.to_string());
        }
        for (tool, args, body) in extra {
            p.extra.insert(extra_key(tool, args), Arc::new(body.clone()));
        }
        p
    }
}
