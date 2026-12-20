//! Army exercises: divisions train toward the game's training maximum and the country earns army
//! experience, paid for with extra attrition and fuel (NDefines.NMilitary TRAINING_* in the
//! loaded defines).
//!
//! Start: the army's card selects the army, the battle plan bar slides in
//! (interface/battleplantools.gui, `battleplantools_window`) and its button `btn_exercise` is
//! clicked; a Shift+click is the bar's own "stop at the maximum" choice (the button carries the
//! shortcuts k and shift+k). Stop: the card's own `btn_stop_training`, shown while the army
//! exercises (interface/leadergroups.gui). Both are found by name in the GUI tree, nothing by a
//! fixed position.
//!
//! Both clicks open the game's generic confirmation ("Start Exercise" / "Stop Exercise",
//! CONFIRM_START_TRAINING / CONFIRM_STOP_TRAINING): its accept button is clicked, or nothing
//! starts (ex1-ex3: the click landed, the card never showed the marker).
//!
//! Readback: the card's `training_marker` (tooltip UNITS_VIEW_EXERCISING) is shown while the army
//! exercises, and `icn_exercise_stop_at_max` while it stops at the maximum. The card is read, not
//! the click: a refusal of the game (no division can train, the button disabled) leaves the marker
//! as it was and the call reports it.
use super::super::special_projects::popup_confirm;
use super::super::{
    invasion::BATTLE_PLAN_TOOLS,
    kit,
    ui::{clear_notices, read, settled, wait},
};
use super::{card_widget, clear_selection, select_army_quick, GAME};
use crate::{
    error::{Error, Result},
    gui_tree,
    memory::Reader,
    platform::{game_input::GameInput, Process},
};
use serde_json::{json, Value};
use std::time::Duration;

const BAR: &str = "battleplantools_window";
/// The bar's exercise button, and the animated one it shows while the selection exercises.
const START: &str = "btn_exercise";
const START_ANIM: &str = "btn_exercise_anim";
/// The card's stop button and markers.
const STOP: &str = "btn_stop_training";
const MARKER: &str = "training_marker";
const AT_MAX: &str = "icn_exercise_stop_at_max";

/// What an army card shows of exercises.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct Shown {
    pub exercising: bool,
    pub stop_at_max: bool,
}
impl Shown {
    pub(in super::super) fn json(self) -> Value {
        json!({"exercising":self.exercising,"stop_at_max":self.stop_at_max})
    }
}

fn shown(r: &Reader<'_>, image: u64, army: &str, name: &str) -> Result<bool> {
    match card_widget(r, image, army, name) {
        Ok(w) => gui_tree::shown(r, w),
        Err(e) if e.code == "gui_target_unavailable" && name == AT_MAX => Ok(false),
        Err(e) => Err(e),
    }
}

/// Whether `army` exercises now, from its card.
pub(in super::super) fn state(r: &Reader<'_>, image: u64, army: &str) -> Result<Shown> {
    let exercising = shown(r, image, army, MARKER)?;
    let stop_at_max = exercising && shown(r, image, army, AT_MAX)?;
    Ok(Shown {
        exercising,
        stop_at_max,
    })
}

/// Whether the card says what was asked: on/off, and the stop at the maximum when asked for.
pub(in super::super) fn reached(now: Shown, on: bool, stop_at_max: bool) -> bool {
    if !on {
        return !now.exercising;
    }
    now.exercising && (!stop_at_max || now.stop_at_max)
}

/// How long a card that does not yet show the order is read again before the receipt closes: the
/// order runs on the game's thread after the post (bu193fa/fb: the first read came
/// 30-50 ms after the post and closed half the orders NotApplied). Inside the journal's 3 s
/// settlement window.
pub(in super::super) const RUN_WAIT: Duration = Duration::from_millis(1_500);

/// What one settlement read of an exercise order says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Receipt {
    Reached,
    Diverged,
    Unchanged,
    /// not there yet and RUN_WAIT not over: read again
    ReadAgain,
}

/// The receipt of an exercise order from one read: `done` armies of `total` show the asked state
/// (`before` did before the order). Every army there closes Verified at once; otherwise the read
/// waits RUN_WAIT (the order may not have run yet), then a partial change is Diverged and none is
/// NotApplied. A `retry` of a journaled order closes on the read (Diverged, as before), and so
/// does an order the game refused for every army (`all_refused`: nothing will run).
pub(in super::super) fn receipt(
    done: usize,
    total: usize,
    before: usize,
    retry: bool,
    all_refused: bool,
    since_first_read: Duration,
) -> Receipt {
    if done == total {
        return Receipt::Reached;
    }
    if !retry && !all_refused && since_first_read < RUN_WAIT {
        return Receipt::ReadAgain;
    }
    if done > before || retry {
        Receipt::Diverged
    } else {
        Receipt::Unchanged
    }
}

/// The armies of `names` whose every division the army read (hoi4_armies) shows at the training maximum
/// (`experience.at_training_max`): a start gains them nothing and the game takes it without effect. An army the
/// read lacks or whose experience is unread is not named (the card's read-back judges it). Pure.
pub(in super::super) fn at_training_max(read: &Value, names: &[String]) -> Vec<String> {
    let rows = read["armies"].as_array();
    names
        .iter()
        .filter(|n| {
            rows.into_iter().flatten().any(|a| {
                a["army"].as_str() == Some(n.as_str())
                    && a["experience"]["at_training_max"].as_bool() == Some(true)
            })
        })
        .cloned()
        .collect()
}

/// The bar's exercise button (the plain one, or the animated one while exercising).
fn bar_button(r: &Reader<'_>, image: u64) -> Result<Option<(gui_tree::Rect, bool)>> {
    let Some(view) = kit::find_view(r, image, BATTLE_PLAN_TOOLS)? else {
        return Ok(None);
    };
    let Some(bar) = kit::find_window(r, image, view, BAR)? else {
        return Ok(None);
    };
    for name in [START, START_ANIM] {
        let Some(button) = kit::find_deep(r, image, bar, name, 6)? else {
            continue;
        };
        if !gui_tree::shown(r, button)? {
            continue;
        }
        if let Ok(rect) = gui_tree::rect(r, image, button, GAME) {
            if rect.x >= 0 && rect.y >= 0 {
                return Ok(Some((rect, gui_tree::disabled(r, button)?)));
            }
        }
    }
    Ok(None)
}

/// Accept the Start/Stop Exercise confirmation the click opens (up to ~2 s for it to show; none
/// shown is left to the card readback). Another confirmation is declined and refused.
fn accept_exercise_confirm(process: &dyn Process, keys: &dyn GameInput) -> Result<bool> {
    let mut found = None;
    for _ in 0..20 {
        found = read(process, popup_confirm)?;
        if found.is_some() {
            break;
        }
        crate::phase::sleep(Duration::from_millis(100));
    }
    let Some((title, accept, decline)) = found else {
        return Ok(false);
    };
    if !confirm_is_exercise(&title) {
        let (x, y) = decline.center();
        keys.click(GAME, x, y)?;
        return Err(Error::new(
            "unexpected_dialog",
            format!("A confirmation titled {title:?} appeared instead of Start/Stop Exercise; it was declined"),
        ));
    }
    let (x, y) = accept.center();
    keys.click(GAME, x, y)?;
    wait(process, "exercise confirmation closed", |r, i| {
        Ok(popup_confirm(r, i)?.is_none())
    })?;
    Ok(true)
}
/// The exercise dialogs' titles (CONFIRM_START_TRAINING "Start Exercise", CONFIRM_STOP_TRAINING
/// "Stop Exercise"; a localised game says it in its own words, so "exercise" or "training").
pub(in super::super) fn confirm_is_exercise(title: &str) -> bool {
    let t = title.to_lowercase();
    t.contains("exercise") || t.contains("training")
}
/// Start (`on`) or stop exercises of `army` and wait for its card to say so. A start with
/// `stop_at_max` uses the bar's Shift+click; when that opens nothing (gp1: neither
/// Shift+click nor Shift+K started an exercise or showed a dialog, the plain click did) the army
/// is started with the plain click and `Ok(true)` says the stop at the maximum is not set (the
/// exercise then runs until it is stopped). An army already in the asked state is left alone.
pub(in super::super) fn set(
    process: &dyn Process,
    keys: &dyn GameInput,
    army: &str,
    on: bool,
    stop_at_max: bool,
) -> Result<bool> {
    clear_notices(process, keys)?;
    let before = read(process, |r, i| state(r, i, army))?;
    if reached(before, on, stop_at_max) {
        return Ok(false);
    }
    if !on || before.exercising {
        // stop from the card (also the first half of switching to stop at the maximum)
        let rect = settled(process, "stop training button", |r, i| {
            let w = card_widget(r, i, army, STOP)?;
            if !gui_tree::shown(r, w)? {
                return Err(Error::new(
                    "gui_target_unavailable",
                    "The army card shows no stop-training button",
                ));
            }
            gui_tree::rect(r, i, w, GAME)
        })?;
        let (x, y) = rect.center();
        keys.click(GAME, x, y)?;
        let _ = accept_exercise_confirm(process, keys)?;
        wait(process, "exercise stopped", |r, i| {
            Ok(!state(r, i, army)?.exercising)
        })
        .map_err(|_| {
            Error::new(
                "input_readback_failed",
                format!("The stop-training click on {army}'s card left the army exercising"),
            )
        })?;
        if !on {
            return Ok(false);
        }
    }
    select_army_quick(process, keys, army)?;
    let found = settled(process, "exercise button", bar_button);
    let (rect, disabled) = match found {
        Ok(Some(b)) => b,
        Ok(None) | Err(_) => {
            let _ = clear_selection(process, keys);
            return Err(Error::new(
                "gui_target_unavailable",
                format!("The battle plan bar ({BAR}) shows no {START} button with {army} selected"),
            ));
        }
    };
    if disabled {
        let _ = clear_selection(process, keys);
        return Err(Error::new(
            "exercise_unavailable",
            format!(
                "The game disables the exercise button for {army} now (its tooltip says why: \
                 no division that can train, at the maximum already, or out of supply)"
            ),
        ));
    }
    let (x, y) = rect.center();
    let mut plain = false;
    if stop_at_max {
        keys.shift_click(GAME, x, y)?;
        let opened = match accept_exercise_confirm(process, keys) {
            Ok(opened) => opened,
            Err(e) => {
                let _ = clear_selection(process, keys);
                return Err(e);
            }
        };
        if !opened && !read(process, |r, i| state(r, i, army))?.exercising {
            keys.click(GAME, x, y)?;
            plain = true;
        }
    } else {
        keys.click(GAME, x, y)?;
    }
    if !stop_at_max || plain {
        if let Err(e) = accept_exercise_confirm(process, keys) {
            let _ = clear_selection(process, keys);
            return Err(e);
        }
    }
    let done = wait(process, "exercise started", |r, i| {
        Ok(reached(state(r, i, army)?, true, stop_at_max && !plain))
    });
    let _ = clear_selection(process, keys);
    done.map(|_| plain).map_err(|_| {
        let now = read(process, |r, i| state(r, i, army)).ok();
        Error::new(
            "action_not_applied",
            format!(
                "The exercise click for {army} did not show on its card (card now: {})",
                now.map(|s| s.json().to_string())
                    .unwrap_or_else(|| "unreadable".into())
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(exercising: bool, stop_at_max: bool) -> Shown {
        Shown {
            exercising,
            stop_at_max,
        }
    }

    #[test]
    fn the_card_decides_whether_the_order_was_carried_out() {
        assert!(reached(s(true, true), true, true));
        assert!(reached(s(true, false), true, false));
        // exercising without the stop at the maximum is not what was asked
        assert!(!reached(s(true, false), true, true));
        assert!(!reached(s(false, false), true, false));
        assert!(reached(s(false, false), false, false));
        assert!(!reached(s(true, true), false, true));
    }

    #[test]
    fn an_order_not_yet_run_is_read_again_before_its_receipt_closes() {
        let ms = Duration::from_millis;
        // bu193fa 1938.12.01: 5 armies posted, the first read 40 ms later shows none exercising;
        // it is no longer closed NotApplied on that read
        assert_eq!(receipt(0, 5, 0, false, false, ms(40)), Receipt::ReadAgain);
        assert_eq!(receipt(2, 5, 0, false, false, ms(400)), Receipt::ReadAgain);
        // the order ran: Verified as soon as every card shows it
        assert_eq!(receipt(5, 5, 0, false, false, ms(40)), Receipt::Reached);
        assert_eq!(receipt(5, 5, 0, false, false, ms(900)), Receipt::Reached);
        // after the wait: nothing moved is NotApplied, a part is Diverged
        assert_eq!(receipt(0, 5, 0, false, false, RUN_WAIT), Receipt::Unchanged);
        assert_eq!(receipt(3, 5, 0, false, false, ms(2_000)), Receipt::Diverged);
        // the game refused every army: nothing will run, the first read decides
        assert_eq!(receipt(0, 5, 0, false, true, ms(10)), Receipt::Unchanged);
        // a retry of a journaled order closes on its read, as before
        assert_eq!(receipt(0, 5, 0, true, false, ms(10)), Receipt::Diverged);
        // the wait fits the journal's settlement window (3 s)
        assert!(RUN_WAIT < Duration::from_millis(3_000));
    }

    #[test]
    fn an_army_at_the_training_maximum_is_named_not_ordered() {
        // the stream run's read at the NotApplied order (1937.02.17): Army 2 13 of 13 regular, Army 3 below
        let read = json!({"armies": [
            {"army": "Army 2", "experience": {"at_training_max": true, "levels": {"regular": 13}}},
            {"army": "Army 3", "experience": {"at_training_max": false}},
            {"army": "Army 4", "experience": {"unavailable": "no defines"}}]});
        let names: Vec<String> = ["Army 2", "Army 3", "Army 4", "Army 9"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(at_training_max(&read, &names), vec!["Army 2".to_string()]);
        assert!(at_training_max(&json!({}), &names).is_empty());
    }

    #[test]
    fn only_the_exercise_dialogs_are_accepted() {
        assert!(confirm_is_exercise("Start Exercise"));
        assert!(confirm_is_exercise("Stop Exercise"));
        assert!(!confirm_is_exercise("Stop project"));
        assert!(!confirm_is_exercise("Disband division"));
    }
}
