//! The verification step of the generic route: a read the game answers before and after an input,
//! and what must hold of one value in it afterwards. Any read tool serves (a typed read such as
//! hoi4_country_status, hoi4_states or hoi4_decisions_list, or hoi4_ui_inspect for a mod's own
//! panel), so a mod's mechanic is proved from what the game shows, never from "something moved".
//!
//! A probe names the read (`tool`, `args`), the dotted `path` of one value in its answer
//! (`uitree::flatten` keys: arrays of objects by their name/key/id/tag/resource) and one of:
//! `expect` (the value afterwards equals this: numbers by value, text without case and spacing),
//! `contains` (the text afterwards contains this), `direction` up/down (a number rose/fell) or
//! nothing / "any" (the value differs from before, appearing counts). Pure; the tool layer calls
//! the reads.
use super::uitree;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    pub tool: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub args: Map<String, Value>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
}

/// Read tools a probe may call: pure reads only (no lease in their schema is checked by the
/// caller); never an acting, store or test tool.
pub fn probe_tool_allowed(tool: &str) -> bool {
    tool.starts_with("hoi4_")
        && super::skills::step_tool_allowed(tool)
        && !matches!(tool, "hoi4_ui_act" | "hoi4_skill_run")
}

impl Probe {
    /// What is wrong with this probe, in words a small model can act on.
    pub fn problem(&self) -> Option<String> {
        if !probe_tool_allowed(&self.tool) {
            return Some(format!(
                "verify.tool {:?} must be a read tool (e.g. hoi4_country_status, hoi4_states, hoi4_ui_inspect)",
                self.tool
            ));
        }
        if self.path.trim().is_empty() {
            return Some("verify.path: the dotted path of one value in the read's answer (e.g. \"political_power\")".into());
        }
        if self.args.contains_key("lease_token") || self.args.contains_key("request_id") {
            return Some("verify.args: a read takes no lease_token or request_id".into());
        }
        let set = [
            self.expect.is_some(),
            self.contains.is_some(),
            self.direction.is_some(),
        ];
        if set.iter().filter(|b| **b).count() > 1 {
            return Some("verify: give at most one of expect, contains, direction".into());
        }
        if !matches!(
            self.direction.as_deref(),
            None | Some("up" | "down" | "any")
        ) {
            return Some("verify.direction: up, down or any".into());
        }
        None
    }
}

/// The value at a dotted path of a read's answer.
pub fn value_at(v: &Value, path: &str) -> Option<Value> {
    let mut flat = BTreeMap::new();
    uitree::flatten("", v, 0, &mut flat);
    flat.get(path).cloned()
}

/// Paths of a read's answer that share the first segment of `path` (or every path when none
/// does), at most 12: what a small model needs to correct a wrong path.
pub fn near_paths(v: &Value, path: &str) -> Vec<String> {
    let mut flat = BTreeMap::new();
    uitree::flatten("", v, 0, &mut flat);
    let head = path.split('.').next().unwrap_or("");
    let same: Vec<String> = flat
        .keys()
        .filter(|k| k.split('.').next() == Some(head))
        .take(12)
        .cloned()
        .collect();
    if same.is_empty() {
        flat.keys().take(12).cloned().collect()
    } else {
        same
    }
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn equal(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-6,
        _ => match (a.as_str(), b.as_str()) {
            (Some(x), Some(y)) => norm(x) == norm(y),
            _ => a == b,
        },
    }
}

/// Whether the probe holds for the value before and after; `already` says the expected value was
/// there before the input as well (the input changed nothing the probe sees).
pub fn judge(p: &Probe, before: Option<&Value>, after: Option<&Value>) -> (bool, bool) {
    let Some(after) = after else {
        return (false, false);
    };
    if let Some(want) = &p.expect {
        let ok = equal(after, want);
        return (ok, ok && before.is_some_and(|b| equal(b, want)));
    }
    if let Some(part) = &p.contains {
        let has = |v: &Value| {
            v.as_str()
                .map(|s| s.to_lowercase())
                .unwrap_or_else(|| v.to_string())
                .contains(&part.to_lowercase())
        };
        return (has(after), before.is_some_and(has));
    }
    let num = |v: Option<&Value>| v.and_then(Value::as_f64);
    match p.direction.as_deref() {
        Some("up") => (
            matches!((num(before), num(Some(after))), (Some(b), Some(a)) if a > b),
            false,
        ),
        Some("down") => (
            matches!((num(before), num(Some(after))), (Some(b), Some(a)) if a < b),
            false,
        ),
        _ => (before.is_none_or(|b| !equal(b, after)), false),
    }
}

/// The report of one probe: what was read before and after and whether it holds.
pub fn report(p: &Probe, before: Option<&Value>, after_read: Option<&Value>) -> Value {
    let b = before.cloned();
    let a = after_read.and_then(|v| value_at(v, &p.path));
    let (passed, already) = judge(p, b.as_ref(), a.as_ref());
    let mut out = json!({"tool": p.tool, "path": p.path, "before": b, "after": a,
        "passed": passed});
    if already {
        out["already_before"] = json!(true);
    }
    if a.is_none() {
        out["path_missing"] = json!(true);
        if let Some(v) = after_read {
            out["paths_near"] = json!(near_paths(v, &p.path));
        }
    }
    out
}

/// The receipt of an input once its proofs were read: `Verified` when every probe holds,
/// `Diverged` (refused `verify_failed`, the failed paths named) when one does not. An answer
/// without a receipt (a refusal before input) is left as it is.
pub fn settle_receipt(answer: &mut Value, reports: Vec<Value>) {
    if !answer["receipt"].is_object() {
        return;
    }
    let failed: Vec<String> = reports
        .iter()
        .filter(|r| r["passed"] != json!(true))
        .map(|r| {
            format!(
                "{} {} before {} after {}",
                r["tool"].as_str().unwrap_or("?"),
                r["path"].as_str().unwrap_or("?"),
                r["before"],
                r["after"]
            )
        })
        .collect();
    let reached = answer["receipt"]["status"].clone();
    let receipt = &mut answer["receipt"];
    if failed.is_empty() {
        receipt["status"] = json!("Verified");
    } else {
        receipt["status"] = json!("Diverged");
        receipt["detail"]["refused"] = json!("verify_failed");
        receipt["detail"]["message"] = json!(format!(
            "the input reached the game ({reached}) but the proof did not hold: {}",
            failed.join("; ")
        ));
    }
    receipt["detail"]["input_status"] = reached;
    answer["verify"] = json!(reports);
    answer["validated"] = json!(failed.is_empty());
}

/// `hoi4_ui_act` with `verify`: each probe's read before the input, the input, each read after,
/// and the receipt settled from them. `read` goes through the server (the visibility rule applies
/// to every read); `is_read` says a tool is a pure read (no lease in its schema); `act` sends the
/// input without `verify`. Refused before any input when a probe is malformed or its read fails.
pub fn act_verified(
    args: &Value,
    is_read: &dyn Fn(&str) -> bool,
    read: &dyn Fn(&str, &Value) -> crate::error::Result<Value>,
    act: &dyn Fn(&Value) -> crate::error::Result<Value>,
) -> crate::error::Result<Value> {
    let bad = |m: String| crate::error::Error::new("invalid_arguments", m);
    let probes: Vec<Probe> = match &args["verify"] {
        Value::Array(a) => a.clone(),
        v @ Value::Object(_) => vec![v.clone()],
        _ => return Err(bad("verify: one probe object or a list of them".into())),
    }
    .into_iter()
    .map(|v| serde_json::from_value::<Probe>(v).map_err(|e| bad(format!("verify: {e}"))))
    .collect::<crate::error::Result<_>>()?;
    if probes.is_empty() || probes.len() > 4 {
        return Err(bad("verify: 1 to 4 probes".into()));
    }
    for p in &probes {
        if let Some(why) = p.problem() {
            return Err(bad(why));
        }
        if !is_read(&p.tool) {
            return Err(bad(format!(
                "verify.tool {} is not a pure read (it takes a lease)",
                p.tool
            )));
        }
    }
    let before: Vec<Option<Value>> = probes
        .iter()
        .map(|p| read(&p.tool, &Value::Object(p.args.clone())).map(|v| value_at(&v, &p.path)))
        .collect::<crate::error::Result<_>>()
        .map_err(|e| {
            crate::error::Error::new(
                "verify_read_failed",
                format!(
                    "a verify read failed before any input: {} {}",
                    e.code, e.message
                ),
            )
        })?;
    let mut plain = args.clone();
    if let Some(o) = plain.as_object_mut() {
        o.remove("verify");
    }
    let mut answer = act(&plain)?;
    let reports = probes
        .iter()
        .zip(&before)
        .map(|(p, b)| {
            let after = read(&p.tool, &Value::Object(p.args.clone())).ok();
            report(p, b.as_ref(), after.as_ref())
        })
        .collect();
    settle_receipt(&mut answer, reports);
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(v: Value) -> Probe {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn expect_contains_direction_and_any_change_are_judged_from_the_read() {
        let read = json!({"political_power": 120.5, "ideas": [{"name": "caps_trade", "days": 30}],
            "law": "War Economy"});
        assert_eq!(value_at(&read, "ideas.caps_trade.days"), Some(json!(30)));
        let p = probe(
            json!({"tool": "hoi4_country_status", "path": "political_power", "direction": "down"}),
        );
        assert_eq!(
            judge(&p, Some(&json!(145.5)), Some(&json!(120.5))),
            (true, false)
        );
        assert!(!judge(&p, Some(&json!(100)), Some(&json!(120.5))).0);
        let p =
            probe(json!({"tool": "hoi4_country_status", "path": "law", "expect": "war economy"}));
        assert_eq!(
            judge(
                &p,
                Some(&json!("Partial Mobilisation")),
                Some(&json!("War Economy"))
            ),
            (true, false)
        );
        assert_eq!(
            judge(&p, Some(&json!("War Economy")), Some(&json!("War Economy"))),
            (true, true)
        );
        let p = probe(
            json!({"tool": "hoi4_ui_inspect", "path": "windows.caps_window.id", "contains": "caps"}),
        );
        assert!(judge(&p, None, Some(&json!("caps_window"))).0);
        // no expectation: the value changed or appeared
        let p = probe(json!({"tool": "hoi4_decisions_list", "path": "active.0"}));
        assert!(judge(&p, None, Some(&json!("x"))).0);
        assert!(!judge(&p, Some(&json!("x")), Some(&json!("x"))).0);
        assert!(
            !judge(&p, Some(&json!("x")), None).0,
            "a vanished value is no proof"
        );
    }

    #[test]
    fn a_wrong_path_names_the_paths_near_it_and_bad_probes_say_what_to_write() {
        let read = json!({"political_power": 1, "stability": 0.5, "war_support": 0.2});
        let p = probe(json!({"tool": "hoi4_country_status", "path": "politcal_power"}));
        let r = report(&p, None, Some(&read));
        assert_eq!(r["passed"], false);
        assert_eq!(r["path_missing"], true);
        assert!(r["paths_near"]
            .as_array()
            .unwrap()
            .contains(&json!("political_power")));
        assert!(probe(json!({"tool": "hoi4_console", "path": "x"}))
            .problem()
            .is_some());
        assert!(probe(json!({"tool": "hoi4_ui_act", "path": "x"}))
            .problem()
            .is_some());
        assert!(
            probe(json!({"tool": "hoi4_states", "path": "x", "expect": 1, "direction": "up"}))
                .problem()
                .is_some()
        );
        assert!(probe(json!({"tool": "hoi4_states", "args": {"state_ids": [64]}, "path": "states.64.owner", "expect": "GER"}))
            .problem()
            .is_none());
    }

    #[test]
    fn an_input_with_a_proof_is_verified_or_diverged_from_the_reads_around_it() {
        use std::cell::Cell;
        let pp = Cell::new(100.0);
        let reads = Cell::new(0);
        let read = |t: &str, _a: &Value| {
            reads.set(reads.get() + 1);
            assert_eq!(t, "hoi4_country_status");
            Ok(json!({"political_power": pp.get()}))
        };
        let is_read = |t: &str| t != "hoi4_ui_act";
        let args = json!({"widget": "caps_window/buy_button", "request_id": "r1", "lease_token": "l",
            "verify": {"tool": "hoi4_country_status", "path": "political_power", "direction": "down"}});
        let act = |a: &Value| {
            assert!(a.get("verify").is_none(), "the adapter never sees verify");
            pp.set(75.0);
            Ok(json!({"receipt": {"status": "Reached", "detail": {}}}))
        };
        let out = act_verified(&args, &is_read, &read, &act).unwrap();
        assert_eq!(out["receipt"]["status"], "Verified");
        assert_eq!(out["receipt"]["detail"]["input_status"], "Reached");
        assert_eq!(out["verify"][0]["before"], 100.0);
        assert_eq!(out["validated"], true);
        assert_eq!(reads.get(), 2);
        // the click reached the game but nothing was spent
        let still = |_: &Value| Ok(json!({"receipt": {"status": "Reached", "detail": {}}}));
        let out = act_verified(&args, &is_read, &read, &still).unwrap();
        assert_eq!(out["receipt"]["status"], "Diverged");
        assert_eq!(out["receipt"]["detail"]["refused"], "verify_failed");
        // a probe that is no pure read is refused before any input
        let mut bad = args.clone();
        bad["verify"]["tool"] = json!("hoi4_army_move");
        let never = |_: &Value| -> crate::error::Result<Value> { panic!("no input") };
        let not_read = |t: &str| t != "hoi4_army_move";
        assert_eq!(
            act_verified(&bad, &not_read, &read, &never)
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
    }
}
