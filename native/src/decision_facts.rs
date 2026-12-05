//! What can make a decision takeable, read from the running game's scripts (common/decisions,
//! and every effect that sets or clears a country flag in common/ and events/): the inputs its
//! `visible` and `available` triggers depend on, whether it fires only once, and how long its
//! own timers run. builder 272 (pr6b, 5 Dec 2026): the decisions panel opened 12 times in six
//! months for one take; a pending decision absent from the panel whose only visibility input is
//! a flag no script of the running game changes (GER_guns_before_butter: the 1939 start's
//! history file sets GER_inactivate_price_control_measures_flag, nothing clears it) can never
//! appear, so no read is needed for it; one gated on states (GER_eastern_state_development: four
//! Polish states fully controlled) is worth a read only when those states change hands.
// read by the macOS decisions list; other platforms have no decisions panel yet
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use crate::script::{Entry, Val};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

/// Kinds of game input a trigger reads. `focus`: a national focus done; `war`: a war, a faction
/// or a subject relation; `territory`: who owns or controls states (the `states` named);
/// `flag`: a country flag some script sets or clears during play; `date`; `power`: political
/// power; `other`: anything else (stability, variables, scripted triggers, ...).
#[derive(Default, Debug, Clone, PartialEq)]
pub(crate) struct Inputs {
    pub classes: BTreeSet<&'static str>,
    pub states: BTreeSet<i64>,
}

impl Inputs {
    fn json(&self) -> Value {
        json!({"classes": self.classes.iter().collect::<Vec<_>>(),
               "states": self.states.iter().collect::<Vec<_>>()})
    }
}

const STRUCTURAL: &[&str] = &[
    "NOT",
    "AND",
    "OR",
    "if",
    "else",
    "else_if",
    "limit",
    "custom_trigger_tooltip",
    "hidden_trigger",
    "count_triggers",
];
/// Inputs that never change during a game.
const STATIC: &[&str] = &[
    "tag",
    "original_tag",
    "has_dlc",
    "has_game_rule",
    "is_ai",
    "always",
    "tooltip",
    "amount",
    "is_historical_focus_on",
];
const FOCUS: &[&str] = &["has_completed_focus", "focus_progress", "has_focus_tree"];
const WAR: &[&str] = &[
    "has_war",
    "has_war_with",
    "has_defensive_war",
    "has_offensive_war",
    "has_war_together_with",
    "has_capitulated",
    "surrender_progress",
    "is_in_faction",
    "is_in_faction_with",
    "is_faction_leader",
    "is_subject",
    "is_subject_of",
    "is_puppet",
    "exists",
    "any_enemy_country",
];
const TERRITORY: &[&str] = &[
    "is_controlled_by",
    "is_fully_controlled_by",
    "is_owned_by",
    "is_owned_and_controlled_by",
    "controls_state",
    "owns_state",
    "has_full_control_of_state",
    "is_core_of",
    "is_claimed_by",
    "any_owned_state",
    "all_owned_state",
    "any_controlled_state",
    "all_controlled_state",
    "any_state",
    "all_state",
    "any_core_state",
    "all_core_state",
    "num_of_controlled_states",
    "num_of_owned_states",
];

/// The inputs of a trigger block. `dynamic_flags`: the country flags some script sets or clears
/// during play (a flag only a history file sets is fixed for the game). Pure.
pub(crate) fn trigger_inputs(block: &[Entry], dynamic_flags: &HashSet<String>) -> Inputs {
    let mut out = Inputs::default();
    walk(block, dynamic_flags, &mut out);
    out
}

fn walk(block: &[Entry], dynamic_flags: &HashSet<String>, out: &mut Inputs) {
    for e in block {
        let key = e.key.as_str();
        if let Ok(id) = key.parse::<i64>() {
            // a state scope: `763 = { is_fully_controlled_by = ROOT }`
            out.classes.insert("territory");
            out.states.insert(id);
            walk(e.val.block(), dynamic_flags, out);
            continue;
        }
        if STRUCTURAL.contains(&key) || key.is_empty() {
            walk(e.val.block(), dynamic_flags, out);
            continue;
        }
        if STATIC.contains(&key) {
            continue;
        }
        if FOCUS.contains(&key) {
            out.classes.insert("focus");
        } else if WAR.contains(&key) {
            out.classes.insert("war");
        } else if TERRITORY.contains(&key) {
            out.classes.insert("territory");
            if let Some(id) = e.val.scalar().and_then(|s| s.trim().parse::<i64>().ok()) {
                out.states.insert(id);
            }
            walk(e.val.block(), dynamic_flags, out);
        } else if key == "has_country_flag" {
            let flag = match &e.val {
                Val::Scalar(s) => s.trim().to_string(),
                Val::Block(b) => b
                    .iter()
                    .find(|f| f.key == "flag")
                    .and_then(|f| f.val.scalar())
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
            };
            if flag.is_empty() || dynamic_flags.contains(&flag) {
                out.classes.insert("flag");
            }
        } else if key == "date" {
            out.classes.insert("date");
        } else if key == "has_political_power" {
            out.classes.insert("power");
        } else {
            out.classes.insert("other");
        }
    }
}

/// Country flags some effect sets or clears in `texts` (the scripts of common/ and events/):
/// `set_country_flag = F`, `clr_country_flag = F`, `set_country_flag = { flag = F ... }`. A
/// flag spelled with a variable part (`@`, `[`) makes every flag dynamic for safety. Pure.
pub(crate) fn dynamic_flags<'a>(texts: impl Iterator<Item = &'a str>) -> HashSet<String> {
    let mut out = HashSet::new();
    for text in texts {
        let mut rest = text;
        while let Some(at) = ["set_country_flag", "clr_country_flag"]
            .iter()
            .filter_map(|w| rest.find(w).map(|i| (i, w.len())))
            .min()
        {
            let after = &rest[at.0 + at.1..];
            let after = after
                .trim_start()
                .strip_prefix('=')
                .unwrap_or(after)
                .trim_start();
            let name: String = if let Some(block) = after.strip_prefix('{') {
                let inner = block.split('}').next().unwrap_or("");
                inner
                    .split("flag")
                    .nth(1)
                    .map(|s| s.trim_start().trim_start_matches('=').trim_start())
                    .unwrap_or("")
                    .split(|c: char| c.is_whitespace() || c == '}')
                    .next()
                    .unwrap_or("")
                    .to_string()
            } else {
                after
                    .split(|c: char| c.is_whitespace() || c == '}')
                    .next()
                    .unwrap_or("")
                    .to_string()
            };
            if !name.is_empty() {
                out.insert(name);
            }
            rest = &rest[at.0 + at.1..];
        }
    }
    out
}

/// Facts about `keys` from the decision categories `entries` (common/decisions parsed). Pure.
pub(crate) fn facts_from(
    entries: &[Entry],
    keys: &[String],
    dynamic_flags: &HashSet<String>,
) -> Value {
    let mut defs: HashMap<&str, &[Entry]> = HashMap::new();
    for category in entries {
        for d in category.val.block() {
            if let Val::Block(fields) = &d.val {
                defs.entry(d.key.as_str()).or_insert(fields);
            }
        }
    }
    let mut out = serde_json::Map::new();
    for key in keys {
        let Some(fields) = defs.get(key.as_str()) else {
            out.insert(key.clone(), json!({"found": false}));
            continue;
        };
        let field = |name: &str| fields.iter().find(|f| f.key == name);
        let number = |name: &str| {
            field(name)
                .and_then(|f| f.val.scalar())
                .and_then(|s| s.trim().parse::<f64>().ok())
        };
        let inputs = |name: &str| {
            field(name)
                .map(|f| trigger_inputs(f.val.block(), dynamic_flags))
                .unwrap_or_default()
                .json()
        };
        out.insert(
            key.clone(),
            json!({
                "found": true,
                "fire_only_once": field("fire_only_once").and_then(|f| f.val.scalar()) == Some("yes"),
                "days_remove": number("days_remove"),
                "days_re_enable": number("days_re_enable"),
                "visible": inputs("visible"),
                "available": inputs("available"),
            }),
        );
    }
    Value::Object(out)
}

/// The text of every `.txt` script below `dir` (recursive, at most four levels).
pub(crate) fn texts_below(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    collect(dir, &mut files, 0);
    files.sort();
    files
        .into_iter()
        .filter_map(|f| std::fs::read(f).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect()
}

fn collect(dir: &Path, files: &mut Vec<std::path::PathBuf>, depth: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < 4 {
                collect(&path, files, depth + 1);
            }
        } else if path.extension().is_some_and(|e| e == "txt") {
            files.push(path);
        }
    }
}

/// Facts for `keys` from the game content folder `dir` (common/decisions; flags changed by any
/// script of common/ and events/), parsed once per install.
pub(crate) fn facts(dir: &Path, keys: &[String]) -> Value {
    let decisions = crate::script::cached(dir, "decision_defs", |d| {
        crate::script::parse_dir(&d.join("common/decisions"))
    });
    let flags = crate::script::cached(dir, "decision_dynamic_flags", |d| {
        let mut texts = texts_below(&d.join("common"));
        texts.extend(texts_below(&d.join("events")));
        dynamic_flags(texts.iter().map(String::as_str))
    });
    facts_from(&decisions, keys, &flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 1.20.1 definitions pr6b's pending decisions had (common/decisions/GER.txt 1122-1170,
    /// 13986-14016, shortened to their triggers and timers).
    const GER: &str = r#"
    GER_economy = {
        GER_guns_before_butter = {
            available = { }
            visible = { NOT = { has_country_flag = GER_inactivate_price_control_measures_flag } }
            cost = 30
            fire_only_once = yes
        }
        GER_eastern_state_development = {
            available = {
                763 = { is_fully_controlled_by = ROOT }
                5 = { is_fully_controlled_by = ROOT }
                66 = { is_fully_controlled_by = ROOT }
                67 = { is_fully_controlled_by = ROOT }
            }
            cost = 50
            fire_only_once = yes
            days_remove = 30
        }
        GER_northern_state_development = {
            available = { 909 = { is_controlled_by = ROOT } has_completed_focus = GER_x }
            cost = 50
            fire_only_once = yes
            days_remove = 30
        }
    }
    "#;

    #[test]
    fn a_flag_only_a_history_file_sets_is_fixed_and_state_gates_name_their_states() {
        // common/ and events/ of 1.20.1 never set or clear the price-control flag; the 1939
        // start's history file (not scanned) sets it
        let scripts = [
            "focus = { completion_reward = { set_country_flag = GER_other_flag } }",
            "option = { clr_country_flag = { flag = GER_cleared days = 3 } }",
        ];
        let flags = dynamic_flags(scripts.iter().copied());
        assert!(flags.contains("GER_other_flag") && flags.contains("GER_cleared"));
        assert!(!flags.contains("GER_inactivate_price_control_measures_flag"));
        let keys: Vec<String> = [
            "GER_guns_before_butter",
            "GER_eastern_state_development",
            "GER_northern_state_development",
            "GER_missing",
        ]
        .map(String::from)
        .to_vec();
        let f = facts_from(&crate::script::parse(GER), &keys, &flags);
        let guns = &f["GER_guns_before_butter"];
        assert_eq!(guns["fire_only_once"], json!(true));
        assert_eq!(guns["visible"]["classes"], json!([]), "{guns}");
        let east = &f["GER_eastern_state_development"];
        assert_eq!(east["available"]["classes"], json!(["territory"]));
        assert_eq!(east["available"]["states"], json!([5, 66, 67, 763]));
        assert_eq!(east["days_remove"], json!(30.0));
        let north = &f["GER_northern_state_development"];
        assert_eq!(north["available"]["classes"], json!(["focus", "territory"]));
        assert_eq!(f["GER_missing"], json!({"found": false}));
        // the same flag changed by a script: a dynamic input
        let changed = dynamic_flags(
            ["e = { set_country_flag = GER_inactivate_price_control_measures_flag }"]
                .iter()
                .copied(),
        );
        let f = facts_from(&crate::script::parse(GER), &keys, &changed);
        assert_eq!(
            f["GER_guns_before_butter"]["visible"]["classes"],
            json!(["flag"])
        );
    }
}
