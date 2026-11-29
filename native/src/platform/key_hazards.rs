//! Keys the operating system takes before the game sees them.
//!
//! A key chord the desktop reserves never reaches the game: it runs a system action instead.
//! The worst kind stops the game without closing it. On macOS, Control with a function key is a
//! "symbolic hotkey" (Control+F2 moves the keyboard focus to the menu bar): the app's main thread
//! then sits in the system's menu tracking loop, the game clock stops while memory reads still
//! answer, and SIGTERM no longer ends the process (build-up segment bu4e, 29 Nov 2026: the clock
//! stood at 1939.02.19 after the navy map-mode key). The same hazard has other forms elsewhere:
//! on Linux desktops Control+Alt+F1..F12 switch virtual terminals and Alt+F2 / Alt+F4 open the
//! run dialog or close the window; on Windows Alt+F4 closes the window, Shift+F10 opens the
//! context menu, and a lone Alt or F10 puts a window with a system menu into menu mode, which
//! also holds the main loop.
//!
//! Every input backend asks [`reserved`] before it sends a key with a modifier and refuses a
//! reserved chord with `input_reserved_chord`. Plain keys go out with every modifier cleared.
//! The rules are classes (function keys with any modifier, any Command chord, the desktop's
//! Control+arrow and Control+Space) plus the chords the user's own system settings reserve (on
//! macOS read from the user's `com.apple.symbolichotkeys` preferences, read only).
// The preferences and the menu-tracking probe exist on macOS; Windows has no input backend yet.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

/// Device-independent modifier bits (the macOS CGEventFlags values; the X11 backend maps its own
/// modifiers onto the same bits so the rules are shared).
pub(crate) const SHIFT: u64 = 0x2_0000;
pub(crate) const CONTROL: u64 = 0x4_0000;
pub(crate) const OPTION: u64 = 0x8_0000;
pub(crate) const COMMAND: u64 = 0x10_0000;
/// The four chord modifiers.
pub(crate) const MODIFIERS: u64 = SHIFT | CONTROL | OPTION | COMMAND;
/// The device-dependent left/right bits macOS sets beside the four modifiers.
pub(crate) const DEVICE_MODIFIER_BITS: u64 = 0x0000_20ff;

/// Function keys F1..F20 in the platform-neutral (macOS ANSI) numbering of `vk`.
const FUNCTION_KEYS: [u16; 20] = [
    122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
];
const ARROWS: [u16; 4] = [123, 124, 125, 126];
const SPACE: u16 = 49;

pub(crate) fn is_function_key(code: u16) -> bool {
    FUNCTION_KEYS.contains(&code)
}

/// One chord the user's system settings reserve: key code and its modifier bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Chord {
    pub code: u16,
    pub modifiers: u64,
}

/// Why `code` with `modifiers` held must not be sent, or None when the chord is free.
/// `user` holds the chords the user's own settings reserve (empty when unreadable: the class
/// rules still hold).
pub(crate) fn reserved(code: u16, modifiers: u64, user: &[Chord]) -> Option<String> {
    let mods = modifiers & MODIFIERS;
    if mods == 0 {
        return None;
    }
    if is_function_key(code) {
        return Some(format!(
            "a function key with a modifier ({}) is a system shortcut on every desktop (macOS: Control+F1..F8 move the keyboard focus to the menu bar, Dock, window or toolbar and stop the game; Linux: Control+Alt+F-keys switch the terminal, Alt+F4 closes the window; Windows: Alt+F4, Shift+F10)",
            describe(mods)
        ));
    }
    if mods & COMMAND != 0 {
        return Some(format!(
            "a Command chord ({}) is an application menu shortcut on macOS (Command+Q quits, Command+H hides, Command+M minimises)",
            describe(mods)
        ));
    }
    if mods & CONTROL != 0 && (ARROWS.contains(&code) || code == SPACE) {
        return Some(format!(
            "Control with an arrow or Space ({}) switches desktops or the input source on macOS",
            describe(mods)
        ));
    }
    user.iter()
        .find(|c| c.code == code && c.modifiers & MODIFIERS == mods)
        .map(|_| {
            format!(
                "the system settings reserve this chord ({} with key code {code}) for a system action",
                describe(mods)
            )
        })
}

fn describe(mods: u64) -> String {
    let mut parts = Vec::new();
    for (bit, name) in [
        (CONTROL, "Control"),
        (OPTION, "Option/Alt"),
        (SHIFT, "Shift"),
        (COMMAND, "Command"),
    ] {
        if mods & bit != 0 {
            parts.push(name);
        }
    }
    parts.join("+")
}

/// The enabled chords of a `com.apple.symbolichotkeys` preferences dictionary converted to JSON
/// (`AppleSymbolicHotKeys` -> id -> {enabled, value: {parameters: [character, key code,
/// modifier mask]}}). Entries without a key (code 65535) or disabled ones are skipped.
pub(crate) fn parse_symbolic_hotkeys(prefs: &serde_json::Value) -> Vec<Chord> {
    let Some(table) = prefs
        .get("AppleSymbolicHotKeys")
        .and_then(serde_json::Value::as_object)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in table.values() {
        let enabled = match entry.get("enabled") {
            Some(serde_json::Value::Bool(b)) => *b,
            Some(v) => v.as_i64().is_some_and(|n| n != 0),
            None => false,
        };
        if !enabled {
            continue;
        }
        let Some(params) = entry
            .pointer("/value/parameters")
            .and_then(serde_json::Value::as_array)
        else {
            continue;
        };
        let code = params.get(1).and_then(serde_json::Value::as_u64);
        let mask = params.get(2).and_then(serde_json::Value::as_u64);
        if let (Some(code), Some(mask)) = (code, mask) {
            if code < 0xffff && mask & MODIFIERS != 0 {
                out.push(Chord {
                    code: code as u16,
                    modifiers: mask & MODIFIERS,
                });
            }
        }
    }
    out.sort_by_key(|c| (c.code, c.modifiers));
    out.dedup();
    out
}

/// Whether a `sample` report's main-thread call graph shows the app inside the system's menu
/// tracking (the menu bar took the keyboard focus, or a menu is open).
pub(crate) fn sample_shows_menu_tracking(report: &str) -> bool {
    const MARKS: [&str; 4] = [
        "NSMenuBarTrackingSession",
        "_NSKeyboardUIHandleSymbolicHotKey",
        "NSMenuTrackingSession",
        "NSContextMenuTrackingSession",
    ];
    // The main thread's graph runs from its header line to the next thread's header.
    let Some(start) = report.find("com.apple.main-thread") else {
        return false;
    };
    // Frames sit deeper than the four-space thread headers; the next header or the summary
    // after the graphs ends the main thread's part.
    report[start..]
        .lines()
        .skip(1)
        .take_while(|l| l.starts_with("     "))
        .any(|l| MARKS.iter().any(|m| l.contains(m)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_function_key_with_any_modifier_is_reserved_and_a_plain_one_is_not() {
        // F2 (code 120) with Control is macOS's "move focus to the menu bar"
        assert!(reserved(120, CONTROL, &[]).is_some());
        for code in FUNCTION_KEYS {
            for m in [SHIFT, CONTROL, OPTION, COMMAND, CONTROL | OPTION] {
                assert!(reserved(code, m, &[]).is_some(), "{code} {m:x}");
            }
            assert!(reserved(code, 0, &[]).is_none());
        }
        // device-dependent bits alone are not a modifier
        assert!(reserved(120, 0x0001, &[]).is_none());
    }

    #[test]
    fn the_chords_the_game_uses_stay_free() {
        // Control+F opens the Find view; Shift and Option type text
        assert!(reserved(3, CONTROL, &[]).is_none());
        assert!(reserved(0, SHIFT, &[]).is_none());
        assert!(reserved(32, OPTION, &[]).is_none());
        // Command anything, Control+arrows and Control+Space are the desktop's
        assert!(reserved(12, COMMAND, &[]).is_some());
        assert!(reserved(123, CONTROL, &[]).is_some());
        assert!(reserved(49, CONTROL, &[]).is_some());
    }

    #[test]
    fn the_users_own_reserved_chords_are_read_from_the_preferences() {
        let prefs = json!({"AppleSymbolicHotKeys": {
            "60": {"enabled": true, "value": {"parameters": [32, 49, 262144], "type": "standard"}},
            "15": {"enabled": false},
            "200": {"enabled": 1, "value": {"parameters": [102, 3, 0x84_0000]}},
            "201": {"enabled": false, "value": {"parameters": [65535, 0, 0x4_0000]}},
            "164": {"enabled": true, "value": {"parameters": [65535, 65535, 0]}}
        }});
        let user = parse_symbolic_hotkeys(&prefs);
        assert_eq!(
            user,
            vec![
                Chord {
                    code: 3,
                    modifiers: CONTROL
                },
                Chord {
                    code: 49,
                    modifiers: CONTROL
                },
            ]
        );
        // a user who bound Control+F to a system action: the Find chord is refused then
        assert!(reserved(3, CONTROL, &user).is_some());
        assert!(reserved(3, CONTROL | SHIFT, &user).is_none());
        assert!(parse_symbolic_hotkeys(&json!({})).is_empty());
    }

    #[test]
    fn a_sample_report_tells_menu_tracking_on_the_main_thread() {
        let stuck = "Call graph:\n    2000 Thread_1   DispatchQueue_1: com.apple.main-thread  (serial)\n      2000 start\n        2000 -[NSApplication sendEvent:]\n          2000 _NSKeyboardUIHandleSymbolicHotKey\n            2000 -[NSMenuBarTrackingSession handleMenuBarFocusSymbolicHotKey:]\n    2000 Thread_2\n      2000 thread_start\n";
        assert!(sample_shows_menu_tracking(stuck));
        let running = "Call graph:\n    2000 Thread_1   DispatchQueue_1: com.apple.main-thread  (serial)\n      2000 start\n        2000 -[NSApplication run]\n    2000 Thread_2\n";
        assert!(!sample_shows_menu_tracking(running));
        assert!(!sample_shows_menu_tracking(""));
    }
}
