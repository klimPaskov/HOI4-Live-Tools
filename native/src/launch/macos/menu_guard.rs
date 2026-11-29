//! The health guard for a key the system took instead of the game.
//!
//! A key that macOS reads as a symbolic hotkey (Control+F2: "move focus to the menu bar") puts
//! the app's main thread into the system's menu tracking loop: the game clock stops, memory reads
//! and the in-process module still answer, and SIGTERM no longer ends the game (build-up bu4e,
//! 29 Nov 2026, after the navy map-mode key). The input backend now clears every modifier from a
//! plain key and refuses reserved chords (`platform::key_hazards`); this guard is the second
//! line: after our own key, when the game clock has stood still while unpaused, it looks at the
//! game's main thread with the system's `sample` tool (a read of our own game process, the same
//! right the memory reads use), and only when the thread sits in menu tracking it sends Escape
//! once (Escape ends the tracking) and reports the issue. Nothing is sent on a stall with another
//! cause; it is reported for the monitor (`game_not_advancing`).
use crate::{
    pause_guard::Watch,
    platform::{
        game_input::{vk, GameInput},
        key_hazards, Process,
    },
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// How long the clock must stand still after our key before the main thread is looked at: a
/// running game's date moves within a fraction of a second at every speed, and one look costs
/// about a second and a half.
const STALL_AFTER_KEY: Duration = Duration::from_secs(4);
/// How long the clock gets to move again after the Escape.
const RESUME_WAIT: Duration = Duration::from_secs(3);

/// Look for a stall after our last key and act on menu tracking. Returns the report when a stall
/// was found (also written as an `[input_health]` line of the server's log).
pub(super) fn check(process: &dyn Process, keys: &dyn GameInput, watch: &Watch) -> Option<Value> {
    let stall = watch.key_stall(STALL_AFTER_KEY)?;
    let pid = process.identity().map(|i| i.pid)?;
    let tracking = main_thread_in_menu_tracking(pid);
    let mut escaped = false;
    let mut moved = false;
    if tracking == Some(true) && first_escape_for(stall.hour) {
        escaped = keys.press_code(vk::ESCAPE).is_ok();
        let deadline = Instant::now() + RESUME_WAIT;
        while Instant::now() < deadline {
            if crate::game::clock_context(process).is_ok_and(|c| c.date_raw != stall.hour) {
                moved = true;
                break;
            }
            crate::phase::sleep(Duration::from_millis(100));
        }
    }
    let report = json!({
        "code": if tracking == Some(true) { "input_menu_tracking" } else { "game_not_advancing" },
        "game_hour": stall.hour,
        "stalled_ms": stall.since.as_millis() as u64,
        "menu_tracking": tracking,
        "escape_sent": escaped,
        "clock_moved": moved,
        "detail": match (tracking, escaped, moved) {
            (Some(true), true, true) => "the game's main thread sat in the system's menu tracking after our key; one Escape ended it and the clock runs again",
            (Some(true), true, false) => "the game's main thread sat in the system's menu tracking after our key; one Escape was sent but the clock still stands",
            (Some(true), false, _) => "the game's main thread sits in the system's menu tracking; Escape was already sent once for this stall or could not be sent",
            (Some(false), _, _) => "the game clock stands still while unpaused after our key, but the main thread is not in menu tracking: nothing was sent",
            (None, _, _) => "the game clock stands still while unpaused after our key; the main thread could not be looked at: nothing was sent",
        },
    });
    eprintln!("[input_health] {report}");
    Some(report)
}

/// Escape goes once per stall (per standing game hour), never again while the same stall holds.
fn first_escape_for(hour: i32) -> bool {
    static LAST: std::sync::Mutex<Option<i32>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last == Some(hour) {
        return false;
    }
    *last = Some(hour);
    true
}

/// Whether the game's main thread sits in the system's menu tracking, from one second of the
/// system's `sample` tool (None when it cannot be run or read).
/// Linux and Windows have no such look yet: there the stall is reported and nothing is sent (the
/// hazard's forms there: a lone Alt or F10 puts a Windows window into its system menu mode, which
/// holds the main loop the same way; X11 desktops take Control+Alt+F-keys and Alt+F2/F4).
fn main_thread_in_menu_tracking(pid: i32) -> Option<bool> {
    use std::process::{Command, Stdio};
    if !cfg!(target_os = "macos") {
        return None;
    }
    let file =
        std::env::temp_dir().join(format!("hoi4-live-sample-{pid}-{}.txt", std::process::id()));
    let status = Command::new("/usr/bin/sample")
        .arg(pid.to_string())
        .args(["1", "10", "-mayDie", "-file"])
        .arg(&file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    let text = std::fs::read_to_string(&file).ok();
    let _ = std::fs::remove_file(&file);
    if !status.success() {
        return None;
    }
    Some(key_hazards::sample_shows_menu_tracking(&text?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_goes_once_per_standing_hour() {
        assert!(first_escape_for(-77));
        assert!(!first_escape_for(-77));
        assert!(first_escape_for(-78));
    }
}
