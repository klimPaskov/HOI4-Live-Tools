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
    let d = resolve(None, g, &json!(name), &a, false)
        .ok()
        .and_then(|q| compute(g, &q).ok())
        .map(|r| r.0);
    match d {
        Some(d) => {
            json!({"template": name, "divisions": weight, "basis": basis, "stats": super::stats_json(&d)})
        }
        None => json!({"template": name, "divisions": weight, "basis": basis, "unresolved": true}),
    }
}

/// The side of `tag`: the seen templates when our battles showed any (weighted by the divisions
/// the reads counted), else the files' start order of battle. Pure over the store and the files.
pub fn answer(g: &Game, tag: &str, store: &seen::Store) -> Value {
    let seen: Vec<&seen::Seen> = store.values().filter(|s| s.tag == tag).collect();
    let (rows, basis): (Vec<Value>, &str) = if seen.is_empty() {
        let oob = units::oob_counts(&g.history, tag);
        (
            oob.iter()
                .map(|(n, c)| row(g, tag, n, *c as f64, "files"))
                .collect(),
            "files",
        )
    } else {
        (
            seen.iter()
                .map(|s| row(g, tag, &s.template, s.divisions.max(1) as f64, "seen"))
                .collect(),
            "seen",
        )
    };
    let resolved = rows.iter().filter(|r| r["stats"].is_object()).count();
    json!({"country": tag, "basis": if resolved == 0 { "none" } else { basis }, "templates": rows,
        "result": format!("{tag}: {resolved} of {} templates resolved from the files ({basis})", rows.len())})
}

/// The countries one op side call asks: `country` (one tag) or `countries` (several, each once).
#[derive(Debug, PartialEq)]
pub enum Tags {
    One(String),
    Many(Vec<String>),
}

pub fn tags_of(args: &Map<String, Value>) -> Result<Tags, String> {
    match (args.get("country"), args.get("countries")) {
        (Some(_), Some(_)) => Err("side takes country or countries, not both".into()),
        (Some(c), None) => c
            .as_str()
            .map(|t| Tags::One(t.to_string()))
            .ok_or_else(|| "side needs country".into()),
        (None, Some(Value::Array(a))) if !a.is_empty() => {
            let mut tags: Vec<String> = Vec::new();
            for t in a {
                let t = t.as_str().ok_or("countries: tags as strings")?;
                if !tags.iter().any(|x| x == t) {
                    tags.push(t.to_string());
                }
            }
            Ok(Tags::Many(tags))
        }
        _ => Err("side needs country or a non-empty countries list".into()),
    }
}

/// Several countries over one store: each tag's answer exactly as [`answer`] gives it alone.
pub fn answers(g: &Game, tags: &[String], store: &seen::Store) -> Value {
    let sides: Map<String, Value> = tags
        .iter()
        .map(|t| (t.clone(), answer(g, t, store)))
        .collect();
    json!({"sides": sides, "result": format!("{} countries", sides.len())})
}

#[cfg(test)]
mod batch_tests {
    use super::*;

    #[test]
    fn a_side_call_takes_one_country_or_a_list_never_both_or_none() {
        let m = |v: Value| v.as_object().cloned().unwrap();
        assert_eq!(
            tags_of(&m(json!({"country": "POL"}))),
            Ok(Tags::One("POL".into()))
        );
        assert_eq!(
            tags_of(&m(json!({"countries": ["POL", "FRA", "POL"]}))),
            Ok(Tags::Many(vec!["POL".into(), "FRA".into()]))
        );
        assert!(tags_of(&m(json!({"country": "POL", "countries": ["FRA"]}))).is_err());
        assert!(tags_of(&m(json!({"countries": []}))).is_err());
        assert!(tags_of(&m(json!({}))).is_err());
    }

    #[test]
    fn a_batch_answers_each_country_as_its_own_call_would() {
        // no files: every template is unresolved, which the batch must report exactly as a single call does
        let g = Game::load(&std::env::temp_dir().join("hoi4-side-batch-no-files"), &[]);
        let mut store = seen::Store::new();
        let s = seen::Seen {
            tag: "POL".into(),
            template: "Dywizja Piechoty".into(),
            divisions: 3,
            ..Default::default()
        };
        store.insert((s.tag.clone(), s.template.clone()), s);
        let tags: Vec<String> = ["POL", "FRA"].iter().map(|t| t.to_string()).collect();
        let b = answers(&g, &tags, &store);
        for t in &tags {
            assert_eq!(b["sides"][t], answer(&g, t, &store), "{t}");
        }
        assert_eq!(
            b["sides"]["POL"]["templates"][0]["template"],
            "Dywizja Piechoty"
        );
    }
}
