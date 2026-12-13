//! c10 step 5: typed happenings derived from the hourly sections (until hooks in the game are found, each one is the
//! difference between a section's body in two consecutive images):
//! - divisions: arrival (a division that was heading somewhere stands there and heads nowhere), combat_start and
//!   combat_end (the division's battle appears or goes), controller_changed (a province next to an own division
//!   changed hands);
//! - wars: war_declared (a new enemy), capitulation (the enemy's own capitulated flag turns true), war_ended (the
//!   enemy row goes);
//! - events: event_window (an event id opens).
//!
//! Each signal has a sequence number (rising for the process's life), its kind, the game hour of the image it was
//! seen in and its facts. The snapshot section `signals` lists the kept ones (the last 1024); a consumer keeps the
//! last seq it handled. A signal is seen only when the section it comes from is read, so ask for those sections too.
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;

const KEEP: usize = 1024;

#[derive(Default)]
pub struct Signals {
    seq: u64,
    kept: VecDeque<Value>,
}

impl Signals {
    pub fn push(&mut self, hour: i32, kind: &str, facts: Value) {
        self.seq += 1;
        let mut v = json!({"seq": self.seq, "kind": kind, "hour": hour});
        if let (Some(o), Value::Object(f)) = (v.as_object_mut(), facts) {
            o.extend(f);
        }
        self.kept.push_back(v);
        while self.kept.len() > KEEP {
            self.kept.pop_front();
        }
    }
    pub fn body(&self) -> Value {
        json!({"last_seq": self.seq, "signals": self.kept.iter().collect::<Vec<_>>(),
            "derived_from": "consecutive images of the divisions, wars and events sections"})
    }
}

pub fn store() -> &'static Mutex<Signals> {
    static S: std::sync::OnceLock<Mutex<Signals>> = std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(Signals::default()))
}

/// The signals between two bodies of one section (pure).
pub fn derive(section: &str, before: &Value, now: &Value) -> Vec<(&'static str, Value)> {
    match section {
        "divisions" => divisions(before, now),
        "wars" => wars(before, now),
        "events" => events(before, now),
        _ => Vec::new(),
    }
}

fn by_id<'a>(rows: &'a Value, list: &str, key: &str) -> BTreeMap<String, &'a Value> {
    rows[list]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let k = match &r[key] {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return None,
            };
            Some((k, r))
        })
        .collect()
}

/// province -> controller as the rows' neighbourhoods show it (foreign lists and the division's own province)
fn controllers(body: &Value) -> HashMap<i64, String> {
    let mut m = HashMap::new();
    for r in body["divisions"].as_array().into_iter().flatten() {
        let n = &r["neighbours"];
        if let (Some(p), Some(c)) = (r["province"].as_i64(), n["controller"].as_str()) {
            m.insert(p, c.to_string());
        }
        for (tag, list) in n["foreign"].as_object().into_iter().flatten() {
            for q in list
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
            {
                m.insert(q, tag.clone());
            }
        }
    }
    m
}

fn divisions(before: &Value, now: &Value) -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    let was = by_id(before, "divisions", "id");
    for (id, d) in by_id(now, "divisions", "id") {
        let Some(p) = was.get(&id) else { continue };
        let (c0, c1) = (&p["combat"], &d["combat"]);
        if c0.is_null() && !c1.is_null() {
            out.push((
                "combat_start",
                json!({"division": id, "battle": c1["battle"], "side": c1["side"],
                "province": c1["province"], "army": d["army"]}),
            ));
        } else if !c0.is_null() && c1.is_null() {
            out.push(("combat_end", json!({"division": id, "battle": c0["battle"], "side": c0["side"],
                "province": c0["province"], "army": d["army"], "organisation_ratio": d["organisation_ratio"],
                "strength": d["strength"]})));
        } else if !c0.is_null() && c0["battle"] != c1["battle"] {
            out.push((
                "combat_end",
                json!({"division": id, "battle": c0["battle"], "army": d["army"]}),
            ));
            out.push((
                "combat_start",
                json!({"division": id, "battle": c1["battle"], "side": c1["side"],
                "province": c1["province"], "army": d["army"]}),
            ));
        }
        if !p["heading"].is_null() && d["heading"].is_null() && d["province"] == p["heading"] {
            out.push((
                "arrival",
                json!({"division": id, "province": d["province"], "army": d["army"]}),
            ));
        }
    }
    // provinces both images saw (around own divisions): a different controller is a change of hands
    let (c0, c1) = (controllers(before), controllers(now));
    let mut changed: Vec<(&i64, &String, &String)> = c1
        .iter()
        .filter_map(|(p, t)| c0.get(p).filter(|f| *f != t).map(|f| (p, f, t)))
        .collect();
    changed.sort();
    for (p, from, to) in changed {
        out.push((
            "controller_changed",
            json!({"province": p, "from": from, "to": to}),
        ));
    }
    out
}

fn war_rows(body: &Value) -> BTreeMap<String, &Value> {
    body["wars"]["wars"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let k = r["enemy_tag_id"].as_i64()?.to_string();
            Some((k, r))
        })
        .collect()
}

fn wars(before: &Value, now: &Value) -> Vec<(&'static str, Value)> {
    let mut out = Vec::new();
    let (w0, w1) = (war_rows(before), war_rows(now));
    for (k, r) in &w1 {
        match w0.get(k) {
            None => out.push((
                "war_declared",
                json!({"enemy": r["enemy"], "enemy_tag_id": r["enemy_tag_id"],
                "started": r["started"]}),
            )),
            Some(p) => {
                if p["enemy_capitulated"] != json!(true) && r["enemy_capitulated"] == json!(true) {
                    out.push((
                        "capitulation",
                        json!({"enemy": r["enemy"], "enemy_tag_id": r["enemy_tag_id"]}),
                    ));
                }
            }
        }
    }
    for (k, r) in &w0 {
        if !w1.contains_key(k) {
            out.push((
                "war_ended",
                json!({"enemy": r["enemy"], "enemy_tag_id": r["enemy_tag_id"]}),
            ));
        }
    }
    out
}

fn events(before: &Value, now: &Value) -> Vec<(&'static str, Value)> {
    let was = by_id(before, "events", "event");
    by_id(now, "events", "event")
        .into_iter()
        .filter(|(k, _)| !was.contains_key(k))
        .map(|(k, e)| ("event_window", json!({"event": k, "title": e["title"]})))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn division_changes_become_typed_signals() {
        let before = json!({"divisions": [
            {"id": "a", "province": 1, "heading": 2, "combat": null,
             "neighbours": {"controller": "GER", "foreign": {"POL": [5]}}},
            {"id": "b", "province": 3, "heading": null, "combat": {"battle": 9, "side": "attacker", "province": 4}}]});
        let now = json!({"divisions": [
            {"id": "a", "province": 2, "heading": null, "combat": {"battle": 7, "side": "defender", "province": 2},
             "neighbours": {"controller": "GER", "foreign": {"SOV": [5]}}},
            {"id": "b", "province": 3, "heading": null, "combat": null}]});
        let s = derive("divisions", &before, &now);
        let kinds: Vec<&str> = s.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            kinds,
            [
                "combat_start",
                "arrival",
                "combat_end",
                "controller_changed"
            ]
        );
        assert_eq!(s[3].1["from"], "POL");
        assert_eq!(s[3].1["to"], "SOV");
    }

    #[test]
    fn war_and_event_changes_become_typed_signals() {
        let before = json!({"wars": {"wars": [{"enemy_tag_id": 1, "enemy": {"tag": "POL"}, "enemy_capitulated": false},
            {"enemy_tag_id": 2, "enemy": {"tag": "LUX"}}]}});
        let now = json!({"wars": {"wars": [{"enemy_tag_id": 1, "enemy": {"tag": "POL"}, "enemy_capitulated": true},
            {"enemy_tag_id": 3, "enemy": {"tag": "FRA"}}]}});
        let kinds: Vec<&str> = derive("wars", &before, &now)
            .iter()
            .map(|(k, _)| *k)
            .collect();
        assert_eq!(kinds, ["capitulation", "war_declared", "war_ended"]);
        let e = derive(
            "events",
            &json!({"events": [{"event": "x.1"}]}),
            &json!({"events": [{"event": "x.1"}, {"event": "y.2", "title": "T"}]}),
        );
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].1["event"], "y.2");
        let mut st = Signals::default();
        st.push(100, "arrival", json!({"division": "a"}));
        assert_eq!(st.body()["last_seq"], 1);
        assert_eq!(st.body()["signals"][0]["division"], "a");
    }
}
