//! The player's decisions without the decisions view: one in-process read (`{"op":"decisions"}`, one main-thread job)
//! answers every decision the game's own availability function allows for the player's country, with the game's own
//! "can do" of the select-decision command for each (nothing posted), and the country's decision status: in effect,
//! running (a timer), cooldown (days left). The scripts add the category, the political power cost where it is a plain
//! number, whether the decision is targeted or a mission, and its valued effects. No window, no input, no lease.
//!
//! A targeted decision is never taken by key here: its command is another one (the target is part of it); it is listed
//! with `enabled:false` and `blocked:"targeted"`, and hoi4_decision_take with a target keeps the panel route.
use super::inproc::{self, Channel, Mode};
use crate::{
    error::{Error, Result},
    platform::Process,
    script::{Entry, Val},
};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

pub(super) const TOOL: &str = "hoi4_decisions_state";

/// What the scripts say of one decision.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Meta {
    pub category: String,
    pub cost: Option<f64>,
    pub targeted: bool,
    pub mission: bool,
}

/// Per decision key: its category, plain cost, targeted and mission marks (common/decisions: category = { decision =
/// { ... } }). A decision is targeted when its block names targets (target_trigger, targets, target_array,
/// target_root_trigger), a mission when it has days_mission_timeout.
pub(super) fn meta_from(entries: &[Entry]) -> HashMap<String, Meta> {
    let mut out = HashMap::new();
    for category in entries {
        let Val::Block(decisions) = &category.val else {
            continue;
        };
        for d in decisions {
            let Val::Block(fields) = &d.val else {
                continue;
            };
            let has = |k: &str| fields.iter().any(|f| f.key == k);
            let cost = fields
                .iter()
                .find(|f| f.key == "cost")
                .and_then(|f| match &f.val {
                    Val::Scalar(v) => v.trim().parse::<f64>().ok(),
                    _ => None,
                });
            out.insert(
                d.key.clone(),
                Meta {
                    category: category.key.clone(),
                    cost,
                    targeted: has("target_trigger")
                        || has("targets")
                        || has("target_array")
                        || has("target_root_trigger"),
                    mission: has("days_mission_timeout"),
                },
            );
        }
    }
    out
}

fn meta(process: &dyn Process) -> std::sync::Arc<HashMap<String, Meta>> {
    match super::mgmt::game_dir(process) {
        Ok(dir) => crate::script::cached(&dir, "decision_meta", |d| {
            meta_from(&crate::script::parse_dir(&d.join("common/decisions")))
        }),
        Err(_) => std::sync::Arc::new(HashMap::new()),
    }
}

/// The module's answer (`ok` true), else why it did not read.
pub(super) fn read(ch: &mut Channel) -> Result<Value> {
    let reply = ch.call_raw(json!({"op":"decisions"}))?;
    if reply["ok"] != json!(true) {
        return Err(Error::new(
            "inproc_refused",
            format!(
                "the module did not read the decisions: {}",
                reply["reason"].as_str().unwrap_or("no reason given")
            ),
        ));
    }
    Ok(reply)
}

/// One module answer as tool rows (pure). `pp`: political power held (points), None when unread. The first reason a
/// decision cannot be taken now, in the game's own order: targeted (another command), running, cooldown, in effect,
/// political power (a plain script cost above what is held), else a trigger (its visible or available condition).
pub(super) fn rows(reply: &Value, meta: &HashMap<String, Meta>, pp: Option<f64>) -> Vec<Value> {
    let mut out = Vec::new();
    for d in reply["decisions"].as_array().into_iter().flatten() {
        let Some(key) = d["key"].as_str() else {
            continue;
        };
        let m = meta.get(key).cloned().unwrap_or_default();
        let running = d["running"] == json!(true);
        let taken = d["taken"] == json!(true);
        let cooldown = d["cooldown"].as_i64().filter(|c| *c >= 0);
        let game_yes = d["enabled"] == json!(true);
        let enabled = game_yes && !m.targeted;
        let blocked = if enabled {
            Value::Null
        } else if m.targeted {
            json!("targeted")
        } else if running {
            json!("running")
        } else if cooldown.is_some() {
            json!("cooldown")
        } else if taken {
            json!("in_effect")
        } else if matches!((m.cost, pp), (Some(c), Some(p)) if c > p) {
            json!("political_power")
        } else {
            json!("trigger")
        };
        out.push(json!({"decision": key, "title": Value::Null,
            "category": (!m.category.is_empty()).then_some(m.category.as_str()),
            "enabled": enabled, "active_timer": running, "running": running, "in_effect": taken,
            "cooldown_days": cooldown, "cost": m.cost, "targeted": m.targeted, "mission": m.mission,
            "blocked": blocked}));
    }
    out
}

/// The decision object of `key` in a module answer and whether the game's own check allows it now.
pub(super) fn pointer(reply: &Value, key: &str) -> Option<(u64, bool)> {
    reply["decisions"].as_array()?.iter().find_map(|d| {
        (d["key"] == key).then(|| {
            let p = d["p"].as_str()?.strip_prefix("0x")?;
            Some((
                u64::from_str_radix(p, 16).ok()?,
                d["enabled"] == json!(true),
            ))
        })?
    })
}

/// The module read against the panel listing taken at the same moment (pure): the keys each has that the other lacks.
/// Equal when both lists are empty. A targeted decision's panel rows (one per target) count as its one key.
pub(super) fn compare_with_panel(module: &Value, panel: &Value) -> Value {
    let keys = |v: &Value, field: &str| -> std::collections::BTreeSet<String> {
        v["decisions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d[field].as_str().map(str::to_string))
            .collect()
    };
    let m = keys(module, "decision");
    let p = keys(panel, "decision");
    let only_module: Vec<_> = m.difference(&p).cloned().collect();
    let only_panel: Vec<_> = p.difference(&m).cloned().collect();
    json!({"equal": only_module.is_empty() && only_panel.is_empty(), "module": m.len(), "panel": p.len(),
        "only_module": only_module, "only_panel": only_panel})
}

/// A channel to the module unless the session is in GUI mode.
pub(super) fn channel() -> Option<Channel> {
    (inproc::mode() != Mode::Gui)
        .then(Channel::connect)
        .flatten()
}

/// The decisions as rows with the effects of each, from the module (None: no module or it did not read).
pub(super) fn listed(process: &dyn Process) -> Result<Value> {
    let mut ch = channel().ok_or_else(|| {
        Error::new(
            "inproc_unavailable",
            "the in-process module is not connected (or the session is in gui mode)",
        )
    })?;
    let reply = read(&mut ch)?;
    let pp = super::decisions::political_power(process)
        .ok()
        .map(|r| r as f64 / super::decisions::PP_UNITS);
    let mut list = rows(&reply, &meta(process), pp);
    for r in &mut list {
        let key = r["decision"].as_str().unwrap_or_default().to_string();
        r["effects"] = super::decisions::effects(process, &key).unwrap_or(Value::Null);
    }
    Ok(
        json!({"decisions": list, "political_power": pp, "source": "module", "player_only": player_only(&reply),
        "database": reply["database"], "allowed": reply["allowed"], "hidden": reply["hidden"],
        "unavailable": reply["unavailable"], "truncated": reply["truncated"],
        "main_ms": reply["main_ms"], "read_ms": reply["read_ms"]}),
    )
}

/// The rows are the player's own panel when the module walked the country's allowed list (the
/// reply counts it in `allowed`); a reply without that count came from a module that listed the
/// database and vouches for nothing.
fn player_only(reply: &Value) -> bool {
    reply["ok"] == json!(true) && reply["allowed"].is_u64()
}

pub(super) fn call(process: &dyn Process, args: &Map<String, Value>) -> Result<Value> {
    if let Some(k) = args.keys().next() {
        return Err(Error::new(
            "invalid_arguments",
            format!("{TOOL} takes no arguments; not {k}"),
        ));
    }
    listed(process)
}

pub(super) fn tool() -> Value {
    json!({"name": TOOL, "description": "Read-only, no window, no input, no lease: the player's decisions from the in-process module in one main-thread job. Exactly the decisions the player's own panel lists: the country's allowed list (its `allowed` passed) kept when visible in its scope or in effect, running or cooling down (never the whole database; more than the module's cap is an explicit error, never a cut list): decision (key), category, enabled (the game's own \"can do\" of the select-decision command, nothing posted; false for a targeted decision), blocked (null when enabled, else the first of targeted, running, cooldown, in_effect, political_power, trigger), running (its timer runs; also active_timer), in_effect, cooldown_days (null: none), cost (the script's plain cost; null when scripted), targeted, mission and effects (valued from the scripts). Also political_power held and the module's main-thread time. Take one with hoi4_decision_take (alone or in hoi4_orders).",
        "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_read_equals_the_panel_or_names_each_difference() {
        let module =
            json!({"decisions": [{"decision": "a"}, {"decision": "b"}, {"decision": "GRE_x"}]});
        let panel = json!({"decisions": [{"decision": "a"}, {"decision": "b"}, {"decision": "b"}, {"decision": "c"}]});
        let c = compare_with_panel(&module, &panel);
        assert_eq!(c["equal"], false);
        assert_eq!(c["only_module"], json!(["GRE_x"]));
        assert_eq!(c["only_panel"], json!(["c"]));
        let same = compare_with_panel(
            &json!({"decisions": [{"decision": "a"}]}),
            &json!({"decisions": [{"decision": "a"}]}),
        );
        assert_eq!(same["equal"], true);
    }

    fn meta_table() -> HashMap<String, Meta> {
        meta_from(&crate::script::parse(
            "economy_decisions = {
               build_up = { cost = 50 days_remove = 70 }
               scripted = { cost = my_cost }
               strike = { target_trigger = { FROM = { is_neighbor_of = ROOT } } cost = 25 }
               hold_out = { days_mission_timeout = 30 }
             }",
        ))
    }

    #[test]
    fn the_scripts_give_category_cost_target_and_mission() {
        let m = meta_table();
        assert_eq!(
            m["build_up"],
            Meta {
                category: "economy_decisions".into(),
                cost: Some(50.0),
                targeted: false,
                mission: false
            }
        );
        assert_eq!(m["scripted"].cost, None);
        assert!(m["strike"].targeted);
        assert!(m["hold_out"].mission);
    }

    #[test]
    fn the_read_vouches_player_only_when_it_walked_the_allowed_list() {
        assert!(player_only(
            &json!({"ok": true, "allowed": 41, "decisions": []})
        ));
        assert!(!player_only(&json!({"ok": true, "decisions": []})));
        assert!(!player_only(&json!({"ok": false, "allowed": 41})));
    }

    #[test]
    fn each_row_names_the_first_reason_in_the_games_order() {
        let reply = json!({"ok": true, "decisions": [
            {"p": "0x6000", "key": "build_up", "enabled": true, "taken": false, "running": false, "cooldown": -1},
            {"p": "0x6008", "key": "strike", "enabled": true, "taken": false, "running": false, "cooldown": -1},
            {"p": "0x6010", "key": "hold_out", "enabled": false, "taken": true, "running": true, "cooldown": -1},
            {"p": "0x6018", "key": "scripted", "enabled": false, "taken": true, "running": false, "cooldown": 12},
            {"p": "0x6020", "key": "unknown_in_files", "enabled": false, "taken": true, "running": false, "cooldown": -1},
            {"p": "0x6028", "key": "build_up2", "enabled": false, "taken": false, "running": false, "cooldown": -1}]});
        let mut m = meta_table();
        m.insert(
            "build_up2".into(),
            Meta {
                category: "c".into(),
                cost: Some(80.0),
                ..Default::default()
            },
        );
        let r = rows(&reply, &m, Some(60.0));
        let by = |k: &str| r.iter().find(|x| x["decision"] == k).unwrap().clone();
        assert_eq!(by("build_up")["enabled"], true);
        assert_eq!(by("build_up")["blocked"], Value::Null);
        assert_eq!(by("build_up")["category"], "economy_decisions");
        assert_eq!(
            by("strike")["enabled"],
            false,
            "a targeted decision is never taken by key"
        );
        assert_eq!(by("strike")["blocked"], "targeted");
        assert_eq!(by("hold_out")["blocked"], "running");
        assert_eq!(by("hold_out")["active_timer"], true);
        assert_eq!(by("scripted")["blocked"], "cooldown");
        assert_eq!(by("scripted")["cooldown_days"], 12);
        assert_eq!(by("unknown_in_files")["blocked"], "in_effect");
        assert_eq!(by("unknown_in_files")["category"], Value::Null);
        assert_eq!(by("build_up2")["blocked"], "political_power");
        assert_eq!(
            rows(&reply, &m, None)
                .iter()
                .find(|x| x["decision"] == "build_up2")
                .unwrap()["blocked"],
            "trigger"
        );
        assert_eq!(pointer(&reply, "build_up"), Some((0x6000, true)));
        assert_eq!(pointer(&reply, "hold_out"), Some((0x6010, false)));
        assert_eq!(pointer(&reply, "absent"), None);
    }
}
