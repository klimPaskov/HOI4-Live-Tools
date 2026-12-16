//! The player's own picks through the in-process module (engineer 75, family `picks`): a national focus, posted as the
//! focus tree's start button posts it (SetNationalFocus(own tag, the focus)) after the game's own "can start" check with
//! the player's country. hoi4_focus_start keeps its name, schema and Verified read; the mouse path stays the fallback.
//! The family is off under `HOI4_BACKEND=auto` until its live session (S7-PICKS) passes.
//!
//! bridge c9 slice 2 (BED-focus-reason.md): the module answers with the game's own reason. The start button's rules come
//! first (a focus in progress, this one or another, or completed: the button never posts then, and the module refuses
//! too, because the command itself would replace the focus in progress); then the game's "can start", taken apart in its
//! own order when it says no (prerequisites, mutually exclusive, capitulated, allow_branch, available). The reason is
//! the game's own localisation key (FOCUS_CANNOT_START, FOCUS_OTHER_IN_PROGRESS, ...) plus the part that failed. A
//! check (flag 2) asks the same and posts nothing.
use super::inproc::{game_refused, Channel, Routed};
use super::inproc_units::{request, routed};
use serde_json::{json, Value};

/// A national focus of the own tree (its address from the own-tree walk; the module checks its exact class again).
pub(super) fn focus(ch: &mut Channel, focus: u64) -> Routed {
    match request("picks.focus", &[focus], &[], &[], None).and_then(|r| ch.post_raw(r)) {
        Ok(reply) if game_refused(&reply) => Routed::Refused(refusal_text(&reply)),
        Ok(reply) => routed(reply, "this focus now"),
        Err(e) => super::inproc::after_error(&e),
    }
}

/// The refusal message with the game's reason (key, part and its detail), e.g. "this focus now: the game says
/// FOCUS_CANNOT_START (prerequisites; needs one of GER_rhineland)".
pub(super) fn refusal_text(reply: &Value) -> String {
    let why = &reply["why"];
    let Some(key) = why["key"].as_str() else {
        return "this focus now".to_string();
    };
    let mut parts = Vec::new();
    if let Some(p) = why["part"].as_str() {
        parts.push(p.to_string());
    }
    let list = |v: &Value| {
        v.as_array().map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
    };
    if let Some(l) = list(&why["needs_one_of"]).filter(|l| !l.is_empty()) {
        parts.push(format!("needs one of {l}"));
    }
    if let Some(l) = list(&why["completed"]).filter(|l| !l.is_empty()) {
        parts.push(format!("excluded by {l}"));
    }
    if let Some(o) = why["other"].as_str() {
        parts.push(format!("{o} is in progress"));
    }
    if parts.is_empty() {
        format!("this focus now: the game says {key}")
    } else {
        format!("this focus now: the game says {key} ({})", parts.join("; "))
    }
}

/// The game's own answer for one focus without posting it (flag 2): {"can_start": bool, "key", "part", ...} as the
/// module read it, or None when the module did not answer (the script reading stays the only answer then).
/// live F70 (-zq): as focus_check, with the module's refusal (e.g. its stage-2 rate limit of 128 requests a minute)
/// as Err, so the rows the game did not answer say why instead of silently falling back to the script.
pub(super) fn focus_check_why(ch: &mut Channel, focus: u64) -> Result<Option<Value>, String> {
    let mut req = request("picks.focus", &[focus], &[], &[], None).map_err(|e| e.message)?;
    req["flag"] = json!(2);
    let reply = ch.post_raw(req).map_err(|e| e.message)?;
    // live F82 (-zu): a refusal (the rate limit, the family off) came back as a reply without a result and the row
    // fell silently to the script; it is the row's unanswered reason now
    if reply["ok"].as_bool() != Some(true) && reply["per_object"][0]["result"].is_null() {
        if let Some(e) = reply["error"].as_str().or(reply["reason"].as_str()) {
            return Err(e.to_string());
        }
    }
    Ok(check_answer(&reply))
}

/// Every focus check in one module request (post_many of flag-2 checks: one main-thread job). None when the module
/// refused the batch as a whole (an older module), so the caller asks one at a time; a key without an address answers
/// why it was not asked.
pub(super) fn focus_checks_many(
    process: &dyn crate::platform::Process,
    keys: &[String],
) -> Option<Vec<Option<Value>>> {
    let mut asked: Vec<(usize, Value)> = Vec::new();
    let mut out: Vec<Option<Value>> = vec![None; keys.len()];
    for (i, k) in keys.iter().enumerate() {
        match crate::own_focus::focus_address(process, k) {
            Ok(f) => {
                let mut req = request("picks.focus", &[f], &[], &[], None).ok()?;
                req["flag"] = json!(2);
                asked.push((i, req));
            }
            Err(e) => out[i] = Some(json!({"unanswered": format!("not asked: {}", e.message)})),
        }
    }
    if asked.is_empty() {
        return Some(out);
    }
    let reqs: Vec<Value> = asked.iter().map(|(_, r)| r.clone()).collect();
    let answers = super::inproc::post_many(&reqs).ok()?;
    if answers
        .iter()
        .all(|a| a["ok"] == json!(false) && a["stage"] == json!("none") && a["batch"].is_object())
    {
        return None; // the module refused the batch whole: ask one at a time
    }
    for ((i, _), a) in asked.iter().zip(answers) {
        out[*i] = Some(check_answer(&a).unwrap_or_else(|| {
            json!({"unanswered": a["error"].as_str().or(a["reason"].as_str()).unwrap_or("the module's reply carried no answer")})
        }));
    }
    Some(out)
}

/// The answer of a check reply: the module's own result decides can_start; the why object carries the reason.
pub(super) fn check_answer(reply: &Value) -> Option<Value> {
    let can = match reply["per_object"][0]["result"].as_str()? {
        "can_do" => true,
        "refused_by_game_check" => false,
        _ => return None,
    };
    let why = reply["why"].as_object()?;
    let mut out = json!({"can_start": can, "source": "the game's own check (in-process module, nothing posted)"});
    for (k, v) in why {
        out[k] = v.clone();
    }
    Some(out)
}

/// engineer 76 (family `decisions`): an untargeted decision of the own country, as the decisions panel's select posts
/// it: SelectDecision(own tag, the decision) after the game's own "can do" with the player's country.
pub(super) fn decision(ch: &mut Channel, decision: u64) -> Routed {
    match request("decisions.take", &[decision], &[], &[], None).and_then(|r| ch.post_raw(r)) {
        Ok(reply) => routed(reply, "this decision now"),
        Err(e) => super::inproc::after_error(&e),
    }
}

/// The answer every other key of the own tree gets while a focus runs, from one key's answer: the game's start button
/// refuses them all with FOCUS_OTHER_IN_PROGRESS (the running focus named). None when no focus runs. Pure.
pub(super) fn running_answer(answer: &Value, key: &str) -> Option<Value> {
    match answer["key"].as_str()? {
        "FOCUS_OTHER_IN_PROGRESS" => {
            let mut a = answer.clone();
            a["inferred"] = json!("a focus runs: the game was asked once for this call");
            Some(a)
        }
        "FOCUS_IN_PROGRESS" => Some(json!({"can_start": false, "key": "FOCUS_OTHER_IN_PROGRESS",
            "other": key, "source": answer["source"].clone(),
            "inferred": "a focus runs: the game was asked once for this call"})),
        _ => None,
    }
}

/// hoi4_focus_available's rows with the game's answers laid over them (see launch/macos.rs merge_focus_answers).
pub(super) fn merge_answers(report: &mut Value, answers: Option<Vec<Option<Value>>>) {
    let Some(rows) = report["focuses"].as_array_mut() else {
        return;
    };
    let answers = answers.unwrap_or_default();
    for (i, row) in rows.iter_mut().enumerate() {
        match answers.get(i).and_then(Option::as_ref) {
            Some(game) if game.get("unanswered").is_some() => {
                row["state_source"] = json!("script");
                row["game_unanswered"] = game["unanswered"].clone();
            }
            Some(game) => {
                row["script_state"] = row["state"].clone();
                row["state"] = json!(if game["can_start"] == true {
                    "available"
                } else {
                    "unavailable"
                });
                row["state_source"] = json!("game");
                row["game"] = game.clone();
                // live F70 (-zq): with a focus running the game answers FOCUS_OTHER_IN_PROGRESS first and masks every
                // other reason; the script's verdict says what stands once the running focus is done
                if game["key"] == "FOCUS_OTHER_IN_PROGRESS" {
                    row["after_current"] = json!({"state": row["script_state"].clone(),
                        "why": row.get("why").cloned().unwrap_or(Value::Null), "source": "script"});
                }
            }
            None => row["state_source"] = json!("script"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// S1936 (11 Dec 2026): 591 in-game checks in two minutes, all FOCUS_OTHER_IN_PROGRESS: one answer of a running
    /// focus stands for every other key; an ordinary refusal does not.
    #[test]
    fn a_running_focus_answers_every_other_key_once() {
        let other =
            json!({"can_start": false, "key": "FOCUS_OTHER_IN_PROGRESS", "other": "GER_rhineland"});
        let a = running_answer(&other, "GER_x").unwrap();
        assert_eq!(a["key"], "FOCUS_OTHER_IN_PROGRESS");
        assert_eq!(a["other"], "GER_rhineland");
        let own = json!({"can_start": false, "key": "FOCUS_IN_PROGRESS"});
        let a = running_answer(&own, "GER_rhineland").unwrap();
        assert_eq!(a["key"], "FOCUS_OTHER_IN_PROGRESS");
        assert_eq!(a["other"], "GER_rhineland");
        assert!(running_answer(
            &json!({"can_start": false, "key": "FOCUS_CANNOT_START"}),
            "k"
        )
        .is_none());
        assert!(running_answer(&json!({"can_start": true}), "k").is_none());
    }

    #[test]
    fn rows_the_game_did_not_answer_say_why_and_a_running_focus_keeps_the_script_reason() {
        let mut report = json!({"focuses": [
            {"key": "a", "state": "unavailable", "why": "branch not allowed"},
            {"key": "b", "state": "available"}]});
        let answers = vec![
            Some(json!({"can_start": false, "key": "FOCUS_OTHER_IN_PROGRESS"})),
            Some(json!({"unanswered": "rate limit: 128 requests in the last minute"})),
        ];
        merge_answers(&mut report, Some(answers));
        let r = &report["focuses"];
        assert_eq!(r[0]["state_source"], "game");
        assert_eq!(r[0]["after_current"]["state"], "unavailable");
        assert_eq!(r[0]["after_current"]["why"], "branch not allowed");
        assert_eq!(r[1]["state_source"], "script");
        assert_eq!(r[1]["state"], "available");
        assert!(r[1]["game_unanswered"]
            .as_str()
            .unwrap()
            .contains("rate limit"));
    }

    #[test]
    fn a_focus_request_carries_one_object_and_nothing_else() {
        let r = request("picks.focus", &[0x6000_1234], &[], &[], None).unwrap();
        assert_eq!(r["cmd"], "picks.focus");
        assert_eq!(r["objs"], "0x60001234");
        assert!(r.get("vals").is_none() && r.get("divs").is_none() && r.get("obj2").is_none());
    }

    #[test]
    fn a_refusal_names_the_games_key_and_the_failed_part() {
        let reply = json!({"posted":0,"objects":1,"per_object":[{"obj":"0x1","result":"refused_by_game_check"}],
            "why":{"key":"FOCUS_CANNOT_START","game_check":false,"part":"prerequisites","group":0,
                   "needs_one_of":["GER_rhineland","GER_x"]}});
        match focus_refusal(&reply) {
            Routed::Refused(m) => assert_eq!(
                m,
                "this focus now: the game says FOCUS_CANNOT_START (prerequisites; needs one of GER_rhineland, GER_x)"
            ),
            other => panic!("{other:?}"),
        }
        let other =
            json!({"why":{"key":"FOCUS_OTHER_IN_PROGRESS","other":"GER_a","game_check":true}});
        assert_eq!(
            refusal_text(&other),
            "this focus now: the game says FOCUS_OTHER_IN_PROGRESS (GER_a is in progress)"
        );
        // an older module without a reason keeps the old text
        assert_eq!(refusal_text(&json!({})), "this focus now");
    }

    fn focus_refusal(reply: &Value) -> Routed {
        if game_refused(reply) {
            Routed::Refused(refusal_text(reply))
        } else {
            routed(reply.clone(), "this focus now")
        }
    }

    #[test]
    fn a_check_answer_is_the_modules_result_with_the_reason() {
        let yes = json!({"result":"can_do","per_object":[{"obj":"0x1","result":"can_do"}],
            "why":{"key":"FOCUS_CAN_START","game_check":true}});
        let a = check_answer(&yes).unwrap();
        assert_eq!(a["can_start"], true);
        assert_eq!(a["key"], "FOCUS_CAN_START");
        let no = json!({"per_object":[{"obj":"0x1","result":"refused_by_game_check"}],
            "why":{"key":"FOCUS_CANNOT_START","game_check":false,"part":"not_available"}});
        let a = check_answer(&no).unwrap();
        assert_eq!(a["can_start"], false);
        assert_eq!(a["part"], "not_available");
        // the button's own refusal with the game's check saying yes is still a no
        let busy = json!({"per_object":[{"obj":"0x1","result":"refused_by_game_check"}],
            "why":{"key":"FOCUS_OTHER_IN_PROGRESS","other":"GER_a","game_check":true}});
        assert_eq!(check_answer(&busy).unwrap()["can_start"], false);
        // the module did not answer (not a live object, policy, no reason): no answer, never a guess
        assert!(
            check_answer(&json!({"per_object":[{"obj":"0x1","result":"not_a_live_object"}]}))
                .is_none()
        );
        assert!(check_answer(&json!({"per_object":[{"obj":"0x1","result":"can_do"}]})).is_none());
    }

    #[test]
    fn the_games_answer_is_the_go_no_go_where_it_answered() {
        let mut report = json!({"focuses":[
            {"focus":"A","state":"available"},
            {"focus":"B","state":"unknown"},
            {"focus":"C","state":"unavailable"}]});
        let answers = vec![
            Some(json!({"can_start":false,"key":"FOCUS_CANNOT_START","part":"not_available"})),
            None,
            Some(json!({"can_start":true,"key":"FOCUS_CAN_START"})),
        ];
        merge_answers(&mut report, Some(answers));
        let r = &report["focuses"];
        assert_eq!(r[0]["state"], "unavailable");
        assert_eq!(r[0]["script_state"], "available");
        assert_eq!(r[0]["state_source"], "game");
        assert_eq!(r[0]["game"]["part"], "not_available");
        assert_eq!(r[1]["state"], "unknown");
        assert_eq!(r[1]["state_source"], "script");
        assert!(r[1].get("game").is_none());
        assert_eq!(r[2]["state"], "available");
        // no module: every row keeps the script's answer and says so
        let mut plain = json!({"focuses":[{"focus":"A","state":"available"}]});
        merge_answers(&mut plain, None);
        assert_eq!(plain["focuses"][0]["state"], "available");
        assert_eq!(plain["focuses"][0]["state_source"], "script");
    }

    #[test]
    fn a_decision_request_carries_one_decision_object() {
        let r = request("decisions.take", &[0x6000_2000], &[], &[], None).unwrap();
        assert_eq!(r["cmd"], "decisions.take");
        assert_eq!(r["objs"], "0x60002000");
        assert!(r.get("vals").is_none() && r.get("obj2").is_none());
    }
}
