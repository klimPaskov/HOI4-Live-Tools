//! op side: a country's divisions as a player can know them, for the odds' side value. Two
//! sources, both FAIR: the enemy templates our own battles showed (the SEEN store, fed only by the
//! player's `hoi4_battles`), each resolved from that country's history files; and, for what no
//! battle has shown yet, the country's start order of battle in its history/units files, weighted
//! by its divisions there. Statistics are those of the history start (technologies, doctrines and
//! designs of the history files): the estimate a player makes from the files, never the enemy's
//! live state. The answer names its basis per template.
use super::{compute, resolve, seen, units, Game};
use serde_json::{json, Map, Value};

/// One estimated template: its name, weight (divisions), basis ("seen" or "files") and statistics.
pub fn row(g: &Game, tag: &str, name: &str, weight: f64, basis: &str) -> Value {
    let mut a = Map::new();
    a.insert("country".into(), json!(tag));
    a.insert("state".into(), json!("start"));
    let d = resolve(None, g, &json!(name), &a, false).ok().and_then(|q| compute(g, &q).ok()).map(|r| r.0);
    match d {
        Some(d) => json!({"template": name, "divisions": weight, "basis": basis, "stats": super::stats_json(&d)}),
        None => json!({"template": name, "divisions": weight, "basis": basis, "unresolved": true}),
    }
}

/// The side of `tag`: the seen templates when our battles showed any (weighted by the divisions
/// the reads counted), else the files' start order of battle. Pure over the store and the files.
pub fn answer(g: &Game, tag: &str, store: &seen::Store) -> Value {
    let seen: Vec<&seen::Seen> = store.values().filter(|s| s.tag == tag).collect();
    let (rows, basis): (Vec<Value>, &str) = if seen.is_empty() {
        let oob = units::oob_counts(&g.history, tag);
        (oob.iter().map(|(n, c)| row(g, tag, n, *c as f64, "files")).collect(), "files")
    } else {
        (seen.iter().map(|s| row(g, tag, &s.template, s.divisions.max(1) as f64, "seen")).collect(), "seen")
    };
    let resolved = rows.iter().filter(|r| r["stats"].is_object()).count();
    json!({"country": tag, "basis": if resolved == 0 { "none" } else { basis }, "templates": rows,
        "result": format!("{tag}: {resolved} of {} templates resolved from the files ({basis})", rows.len())})
}
