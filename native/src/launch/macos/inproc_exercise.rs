//! Army exercises through the in-process module (engineer 136, family `exercise`): COrderSetTrainingCommand, the
//! command the battle plan bar's exercise button posts (Shift+click: stop at the training maximum; the card's stop
//! button: stop), one per army or army group, checked by the game's own "can do" before it is posted. The mouse path
//! missed armies at speed (live 129, g129a: "the exercise click did not show on its card", the plan bar showing no
//! exercise button, the Shift+click's stop at the maximum not taken on 5 of 7 armies). The family is off under
//! `HOI4_BACKEND=auto` until its live session (S37-EXERCISE) passes; the mouse path serves the armies the module does
//! not post for its own reasons.
use super::inproc::Channel;
use super::inproc_units::request;
use super::{armies, ui};
use crate::{
    error::{Error, Result},
    platform::Process,
};
use serde_json::Value;

pub(super) const OP: &str = "exercise.set";

/// The module request: the orders groups, then start 1 / stop 0 and stop at the maximum (stop: 0).
pub(super) fn request_for(groups: &[u64], on: bool, at_max: bool) -> Result<Value> {
    request(
        OP,
        groups,
        &[],
        &[i64::from(on), i64::from(on && at_max)],
        None,
    )
}

/// Each army's answer from the module's reply, in request order: Some(Ok) posted, Some(Err) the game's own check
/// refused it, None the module did not post it for its own reasons (the mouse path decides).
pub(super) fn answers(reply: &Value, armies: &[String]) -> Vec<Option<Result<()>>> {
    let per = reply["per_object"].as_array();
    armies
        .iter()
        .enumerate()
        .map(|(i, army)| {
            let r = per.and_then(|p| p.get(i))?;
            match r["result"].as_str() {
                Some("posted") => Some(Ok(())),
                Some("refused_by_game_check") => Some(Err(Error::new(
                    "refused_by_game_check",
                    format!("The game's own check refused the exercise order for {army}; nothing was posted"),
                ))),
                _ => None,
            }
        })
        .collect()
}

/// Post the exercise order for `names` (armies whose orders group is readable); the armies the module answered, with
/// their answers. None when nothing could be asked (no group readable, the channel failed).
pub(super) fn post(
    ch: &mut Channel,
    process: &dyn Process,
    names: &[String],
    on: bool,
    at_max: bool,
) -> Option<Vec<(String, Result<()>)>> {
    let mut asked = Vec::new();
    let mut groups = Vec::new();
    for name in names.iter().take(32) {
        if let Ok(g) = ui::read(process, |r, i| armies::group_address(r, i, name)) {
            asked.push(name.clone());
            groups.push(g);
        }
    }
    if groups.is_empty() {
        return None;
    }
    let reply = ch.post_raw(request_for(&groups, on, at_max).ok()?).ok()?;
    Some(
        asked
            .iter()
            .cloned()
            .zip(answers(&reply, &asked))
            .filter_map(|(a, r)| r.map(|r| (a, r)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_request_carries_start_and_the_stop_at_the_maximum() {
        let r = request_for(&[0x10, 0x20], true, true).unwrap();
        assert_eq!(r["cmd"], OP);
        assert_eq!(r["objs"], "0x10,0x20");
        assert_eq!(r["vals"], "1,1");
        assert_eq!(request_for(&[0x10], true, false).unwrap()["vals"], "1,0");
        // a stop never asks for the stop at the maximum
        assert_eq!(request_for(&[0x10], false, true).unwrap()["vals"], "0,0");
    }

    #[test]
    fn each_army_gets_the_modules_answer_or_goes_to_the_mouse() {
        let reply = json!({"per_object": [
            {"result": "posted"}, {"result": "refused_by_game_check"}, {"result": "not_a_live_object"}]});
        let names: Vec<String> = ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect();
        let a = answers(&reply, &names);
        assert!(matches!(a[0], Some(Ok(()))));
        assert_eq!(
            a[1].as_ref().unwrap().as_ref().unwrap_err().code,
            "refused_by_game_check"
        );
        assert!(a[2].is_none());
        assert!(a[3].is_none());
    }
}
