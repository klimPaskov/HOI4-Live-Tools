//! D12 (coordinator 9, 10 Dec 2026): the server's argument rules as one function, callable without a game or a
//! session, so the replay gate validates every call the executor emits exactly as the server would. The server runs
//! the same `check` first for the covered tools (launch/macos.rs `call_resolved`), so the two answers cannot differ.
//!
//! `check(name, args)` answers `Ok(())` or `invalid_arguments` with the message. It applies the tool's declared input
//! schema (unknown keys, required keys other than request_id / lease_token, types, integer ranges, array sizes,
//! enums) and the cross-field rules of the handlers. Tools not covered answer `Ok(())` (`covered` says which are).
use crate::error::{Error, Result};
use serde_json::{Map, Value};
use std::sync::OnceLock;

/// The tools whose rules `check` applies.
pub const COVERED: &[&str] = &[
    "hoi4_army_move",
    "hoi4_army_front",
    "hoi4_army_offensive",
    "hoi4_army_plan",
    "hoi4_army_area_defense",
    "hoi4_air_mission",
    "hoi4_air_rebase",
    // live F38 item 3 (w19b): division rows come only without summary:true; a mistyped flag is refused, not ignored
    "hoi4_supply",
    // the tick's navy lane (LW-DENNOR 1940.03): its fleet orders pass the same check before they
    // leave the lane (`plan_run` `State::act`), as the units lane's orders do at the emit
    "hoi4_fleet_region",
    "hoi4_fleet_mission",
    "hoi4_fleet_assign",
    "hoi4_fleet_admiral",
];

pub fn covered(name: &str) -> bool {
    COVERED.contains(&name)
}

fn bad(message: impl Into<String>) -> Error {
    Error::new("invalid_arguments", message.into())
}

fn schema(name: &str) -> Option<&'static Value> {
    static TOOLS: OnceLock<Vec<Value>> = OnceLock::new();
    TOOLS
        .get_or_init(crate::launch::macos::mac_tool_list)
        .iter()
        .find(|t| t["name"] == name)
        .map(|t| &t["inputSchema"])
}

/// What the server's argument checks answer for `name` with `args` (no game, no session).
pub fn check(name: &str, args: &Value) -> Result<()> {
    if !covered(name) {
        return Ok(());
    }
    let args = args
        .as_object()
        .ok_or_else(|| bad("arguments must be an object"))?;
    if let Some(s) = schema(name) {
        check_schema(s, args)?;
    }
    rules(name, args)
}

fn check_schema(schema: &Value, args: &Map<String, Value>) -> Result<()> {
    let empty = Map::new();
    let props = schema["properties"].as_object().unwrap_or(&empty);
    if let Some(k) = args.keys().find(|k| !props.contains_key(k.as_str())) {
        let takes: Vec<&str> = props
            .keys()
            .map(String::as_str)
            .filter(|k| !matches!(*k, "request_id" | "lease_token"))
            .collect();
        return Err(bad(format!(
            "Unexpected input argument {k:?}; this tool takes: {}",
            takes.join(", ")
        )));
    }
    for r in schema["required"].as_array().into_iter().flatten() {
        let r = r.as_str().unwrap_or("");
        if !matches!(r, "request_id" | "lease_token") && !args.contains_key(r) {
            return Err(bad(format!("{r} is required")));
        }
    }
    for (k, v) in args {
        if v.is_null() {
            continue;
        }
        value(k, &props[k], v)?;
    }
    Ok(())
}

fn value(key: &str, s: &Value, v: &Value) -> Result<()> {
    if let Some(any) = s["oneOf"].as_array() {
        return if any.iter().any(|alt| value(key, alt, v).is_ok()) {
            Ok(())
        } else {
            Err(bad(format!("{key}: no allowed form matches")))
        };
    }
    let ok = match s["type"].as_str() {
        Some("integer") => match v.as_i64() {
            Some(n) => {
                let lo = s["minimum"].as_i64().unwrap_or(i64::MIN);
                let hi = s["maximum"].as_i64().unwrap_or(i64::MAX);
                if !(lo..=hi).contains(&n) {
                    return Err(bad(format!("{key} must be {lo}..{hi}")));
                }
                true
            }
            None => false,
        },
        Some("number") => v.is_number(),
        Some("string") => match v.as_str() {
            Some(t) => {
                if let Some(e) = s["enum"].as_array() {
                    if !e.iter().any(|x| x == v) {
                        return Err(bad(format!(
                            "{key} must be one of {}",
                            Value::Array(e.clone())
                        )));
                    }
                }
                let n = t.chars().count() as u64;
                if s["minLength"].as_u64().is_some_and(|m| n < m)
                    || s["maxLength"].as_u64().is_some_and(|m| n > m)
                {
                    return Err(bad(format!("{key}: length out of range")));
                }
                true
            }
            None => false,
        },
        Some("boolean") => v.is_boolean(),
        Some("array") => match v.as_array() {
            Some(a) => {
                let n = a.len() as u64;
                if s["minItems"].as_u64().is_some_and(|m| n < m)
                    || s["maxItems"].as_u64().is_some_and(|m| n > m)
                {
                    return Err(bad(format!("{key}: number of items out of range")));
                }
                for item in a {
                    value(key, &s["items"], item)?;
                }
                true
            }
            None => false,
        },
        Some("object") => v.is_object(),
        _ => true,
    };
    if ok {
        Ok(())
    } else {
        Err(bad(format!(
            "{key} must be {}",
            s["type"].as_str().unwrap_or("valid")
        )))
    }
}

/// The handlers' cross-field rules (the same messages the handlers give).
fn rules(name: &str, a: &Map<String, Value>) -> Result<()> {
    let has = |k: &str| a.get(k).is_some_and(|v| !v.is_null());
    let yes = |k: &str| a.get(k).and_then(Value::as_bool) == Some(true);
    match name {
        "hoi4_army_move" => {
            if has("divisions") && (!has("province_id") || yes("halt")) {
                return Err(bad(
                    "divisions takes a province_id (and state_id) and no halt",
                ));
            }
            if yes("halt") && (has("state_id") || has("province_id")) {
                return Err(bad("halt takes no state_id or province_id"));
            }
            if !yes("halt") && !has("state_id") {
                return Err(bad("state_id must be 1..4095"));
            }
        }
        "hoi4_army_offensive" => {
            if has("states") && has("province_id") {
                return Err(bad(
                    "states draws one line across the states; it takes no province_id",
                ));
            }
        }
        "hoi4_army_front" => {
            if has("from_state") && has("from_states") {
                return Err(bad("give from_state or from_states, not both"));
            }
            let stated = has("against") || has("provinces");
            if yes("narrow") {
                if has("from_state") || has("from_states") {
                    return Err(bad(
                        "narrow takes own_states as the stretch; no from_state / from_states",
                    ));
                }
                let n = a["own_states"].as_array().map_or(0, Vec::len);
                if !(1..=12).contains(&n) || !has("state_id") {
                    return Err(bad("narrow needs own_states: 1..12 own state ids side by side, and state_id (the state across)"));
                }
            } else if !stated && !has("state_id") {
                return Err(bad("state_id must be 1..4095"));
            }
        }
        "hoi4_army_plan" => {
            let any = [
                "execute",
                "mode",
                "clear_orders",
                "delete_order",
                "assign",
                "distribute",
            ]
            .iter()
            .any(|k| has(k));
            if !any {
                return Err(bad("execute or mode is required"));
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn supply_flags_are_typed_so_division_rows_are_not_dropped_silently() {
        assert!(check("hoi4_supply", &json!({})).is_ok());
        assert!(check(
            "hoi4_supply",
            &json!({"summary": false, "army": "Armee Nord"})
        )
        .is_ok());
        assert!(check("hoi4_supply", &json!({"summary": "false"})).is_err());
        assert!(check("hoi4_supply", &json!({"divisions": true})).is_err());
    }

    #[test]
    fn the_gate_gets_the_servers_answer_for_the_executors_calls() {
        // live (refused five times): a move of named divisions with a state and no province
        let e = check(
            "hoi4_army_move",
            &json!({"army":"Armee Nord","state_id":763,"divisions":["00001269:000028a8"],"request_id":"r","lease_token":"l"}),
        )
        .unwrap_err();
        assert_eq!(e.code, "invalid_arguments");
        assert_eq!(
            e.message,
            "divisions takes a province_id (and state_id) and no halt"
        );
        assert!(check(
            "hoi4_army_move",
            &json!({"army":"Armee Nord","state_id":763,"province_id":281,"divisions":["00001269:000028a8"]})
        )
        .is_ok());
        // unknown key, range, cross-field rules
        assert!(check(
            "hoi4_army_offensive",
            &json!({"army":"A","state_id":763,"target":1})
        )
        .unwrap_err()
        .message
        .starts_with("Unexpected input argument \"target\""));
        assert_eq!(
            check("hoi4_army_offensive", &json!({"army":"A","state_id":5000}))
                .unwrap_err()
                .message,
            "state_id must be 1..4095"
        );
        assert!(check(
            "hoi4_army_front",
            &json!({"army":"A","against":"POL","own_states":[54]})
        )
        .is_ok());
        assert!(check("hoi4_army_front", &json!({"army":"A"})).is_err());
        assert_eq!(
            check("hoi4_army_plan", &json!({"army":"A"}))
                .unwrap_err()
                .message,
            "execute or mode is required"
        );
        assert!(check("hoi4_army_plan", &json!({"army":"A","execute":true})).is_ok());
        assert!(check("hoi4_overview", &json!({"x":1})).is_ok());
        for t in COVERED {
            assert!(schema(t).is_some(), "{t} is declared");
        }
    }
}
