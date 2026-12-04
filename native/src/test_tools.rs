//! The testing-mode tools of the native runtime (session_mode.rs): hoi4_console, hoi4_eval_effect,
//! hoi4_fire_event and hoi4_logs, described the way the Python server's tools are
//! (hoi4_live/tools/testmode.py) so one description serves both servers.
//!
//! Portable: command building, argument checks and typing through the platform's `GameInput`
//! (virtual key codes in the ANSI convention the platform layers translate). The adapter
//! (launch/macos.rs) supplies the input lease, the journal and the user folder.
//!
//! The console: the game's console key toggles it (ISO section key, code 10, opened it on the
//! 1.20.1 macOS game by hand on 3 Dec 2026, NOTES t179a; the ANSI grave key, code 50, did nothing
//! on that keyboard; `toggle_key_code` chooses another). Each command is typed character by
//! character and sent with Return; the console is toggled closed at the end. The console's own
//! reply text is NOT read back yet (the native runtime has no screen-text reader): the answer
//! carries the new error.log and game.log lines and the agent verifies the effect with a read
//! tool (politics, events) or hoi4_screenshot when it exists.
use crate::{
    error::{Error, Result},
    platform::game_input::GameInput,
};
use serde_json::{json, Map, Value};

pub const CONSOLE_ACTS: &[&str] = &["hoi4_console", "hoi4_eval_effect", "hoi4_fire_event"];
pub const LOGS_TOOL: &str = "hoi4_logs";
/// ISO section key (US layout on an ISO keyboard): opened the console by hand, t179a.
pub const DEFAULT_TOGGLE: u16 = 10;
const RETURN: u16 = 36;
const BACKSPACE: u16 = 51;
const MAX_COMMAND: usize = 240;

pub fn handles(name: &str) -> bool {
    CONSOLE_ACTS.contains(&name) || name == LOGS_TOOL
}

const NOTE: &str = "Testing tool: open in a testing session (the default); in a campaign it is allowed on your explicit request and marks the run (hoi4_session). Campaign automation never calls it.";

pub fn tools() -> Vec<Value> {
    let lease = json!({"type":"string"});
    let key = json!({"type":"integer","minimum":0,"maximum":127,"description":"virtual key code of the console key (default 10, the ISO section key; 50 is the ANSI grave key)"});
    vec![
        json!({"name":"hoi4_console","description":format!("Run console commands in the game, in order: the console is opened with its key, each command typed and sent with Return, and the console closed again. Returns what was typed, the new error.log and game.log lines, and (in a campaign) the run mark. The console's own reply text is not read back yet: check the effect with a read tool. Characters: letters, digits, space and _ . , - = + : ; ' \" / ( ) [ ] {{ }} < > ! ? @ # % & *. {NOTE}"),"inputSchema":{"type":"object","properties":{"commands":{"type":"array","items":{"type":"string","minLength":1,"maxLength":MAX_COMMAND},"minItems":1,"maxItems":30},"toggle_key_code":key,"request_id":{"type":"string"},"lease_token":lease},"required":["commands","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_eval_effect","description":format!("Execute an inline effect through the console: `eval_effect <scope> = {{ <effect> }}`, or without a scope on the player. Returns the command, new error.log/game.log lines and the run mark in a campaign. {NOTE}"),"inputSchema":{"type":"object","properties":{"effect":{"type":"string","minLength":1,"maxLength":200,"description":"effect script, e.g. add_political_power = 50"},"scope":{"type":"string","maxLength":16,"pattern":"^[A-Za-z0-9_]+$","description":"country tag or state id; omit for the player"},"toggle_key_code":key,"request_id":{"type":"string"},"lease_token":lease},"required":["effect","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_fire_event","description":format!("Fire an event through the console: `event <id> [TAG]`; then the open event windows are read (hoi4_events: title, text, options). Returns them with new error.log/game.log lines and the run mark in a campaign. {NOTE}"),"inputSchema":{"type":"object","properties":{"event":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_.]+$","description":"event id, e.g. my_mod.1"},"tag":{"type":"string","pattern":"^[A-Z][A-Z0-9]{2}$"},"wait_s":{"type":"number","minimum":0,"maximum":10,"default":1.5},"toggle_key_code":key,"request_id":{"type":"string"},"lease_token":lease},"required":["event","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_logs","description":"Read the game logs (error.log, game.log, system, setup, text, exceptions) of the running game's user folder: the lines written since a mark (session = when this server bound the game; console / eval / event = before the last test tool; or your own), folded so a repeated line shows once with its count, optionally filtered (grep: plain case-insensitive text). set_mark records a mark now; tail gives the last N raw lines. Pure file read, allowed in every session, never a mark.","inputSchema":{"type":"object","properties":{"log":{"type":"string","enum":crate::game_logs::LOGS,"default":"error"},"since":{"type":"string","default":"session","description":"a mark name or 'all'"},"grep":{"type":"string","maxLength":200},"limit":{"type":"integer","minimum":1,"maximum":2000,"default":100},"tail":{"type":"integer","minimum":1,"maximum":2000},"set_mark":{"type":"string","pattern":"^[A-Za-z0-9_-]+$","maxLength":64}},"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
    ]
}

/// ANSI virtual key code and Shift of one console character.
pub fn key_for(c: char) -> Option<(u16, bool)> {
    const LETTERS: [u16; 26] = [
        0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7, 16,
        6,
    ];
    const DIGITS: [u16; 10] = [29, 18, 19, 20, 21, 23, 22, 26, 28, 25];
    Some(match c {
        'a'..='z' => (LETTERS[(c as u8 - b'a') as usize], false),
        'A'..='Z' => (LETTERS[(c as u8 - b'A') as usize], true),
        '0'..='9' => (DIGITS[(c as u8 - b'0') as usize], false),
        ' ' => (49, false),
        '-' => (27, false),
        '_' => (27, true),
        '=' => (24, false),
        '+' => (24, true),
        '.' => (47, false),
        '>' => (47, true),
        ',' => (43, false),
        '<' => (43, true),
        '/' => (44, false),
        '?' => (44, true),
        ';' => (41, false),
        ':' => (41, true),
        '\'' => (39, false),
        '"' => (39, true),
        '[' => (33, false),
        '{' => (33, true),
        ']' => (30, false),
        '}' => (30, true),
        '!' => (DIGITS[1], true),
        '@' => (DIGITS[2], true),
        '#' => (DIGITS[3], true),
        '%' => (DIGITS[5], true),
        '&' => (DIGITS[7], true),
        '*' => (DIGITS[8], true),
        '(' => (DIGITS[9], true),
        ')' => (DIGITS[0], true),
        _ => return None,
    })
}

fn typable(command: &str) -> Result<()> {
    if command.trim().is_empty() || command.len() > MAX_COMMAND {
        return Err(Error::new(
            "invalid_arguments",
            format!("a console command is 1..{MAX_COMMAND} characters"),
        ));
    }
    if let Some(c) = command.chars().find(|c| key_for(*c).is_none()) {
        return Err(Error::new(
            "invalid_arguments",
            format!("'{c}' cannot be typed into the console by this tool; nothing was sent"),
        ));
    }
    Ok(())
}

/// The console commands a call asks for (checked before any input).
pub fn commands(name: &str, args: &Map<String, Value>) -> Result<Vec<String>> {
    let text = |k: &str| args.get(k).and_then(Value::as_str);
    let out = match name {
        "hoi4_console" => args
            .get("commands")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty() && a.len() <= 30)
            .ok_or_else(|| Error::new("invalid_arguments", "commands: 1..30 strings"))?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(|s| s.trim().to_string())
                    .ok_or_else(|| Error::new("invalid_arguments", "commands: strings"))
            })
            .collect::<Result<Vec<_>>>()?,
        "hoi4_eval_effect" => {
            let effect = text("effect")
                .map(|e| e.replace(['\n', '\r', '\t'], " ").trim().to_string())
                .filter(|e| !e.is_empty())
                .ok_or_else(|| Error::new("invalid_arguments", "effect required"))?;
            match text("scope") {
                Some(s)
                    if !s.is_empty()
                        && s.len() <= 16
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') =>
                {
                    vec![format!("eval_effect {s} = {{ {effect} }}")]
                }
                Some(_) => return Err(Error::new("invalid_arguments", "scope: a tag or state id")),
                None => vec![format!("eval_effect {effect}")],
            }
        }
        "hoi4_fire_event" => {
            let event = text("event")
                .filter(|e| {
                    !e.is_empty()
                        && e.len() <= 128
                        && e.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
                })
                .ok_or_else(|| Error::new("invalid_arguments", "event: an event id"))?;
            match text("tag") {
                Some(t)
                    if t.len() == 3
                        && t.bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) =>
                {
                    vec![format!("event {event} {t}")]
                }
                Some(_) => return Err(Error::new("invalid_arguments", "tag: three capitals")),
                None => vec![format!("event {event}")],
            }
        }
        _ => return Err(Error::new("invalid_arguments", "not a console tool")),
    };
    for c in &out {
        typable(c)?;
    }
    Ok(out)
}

pub fn toggle_code(args: &Map<String, Value>) -> Result<u16> {
    match args.get("toggle_key_code") {
        None => Ok(DEFAULT_TOGGLE),
        Some(v) => v
            .as_u64()
            .filter(|c| *c <= 127)
            .map(|c| c as u16)
            .ok_or_else(|| Error::new("invalid_arguments", "toggle_key_code: 0..127")),
    }
}

/// The log mark a console tool sets before it types.
pub fn mark_name(name: &str) -> &'static str {
    match name {
        "hoi4_eval_effect" => "eval",
        "hoi4_fire_event" => "event",
        _ => "console",
    }
}

/// Open the console, type every command with Return, close it. Returns what was typed. The
/// console is closed again even when a command fails half way (best effort).
pub(crate) fn type_commands(
    keys: &dyn GameInput,
    toggle: u16,
    commands: &[String],
) -> Result<Value> {
    let pause = |ms: u64| crate::phase::sleep(std::time::Duration::from_millis(ms));
    keys.press_code(toggle)?;
    // the console slides in over about a second; keys during the slide are dropped
    pause(1100);
    let typed = (|| -> Result<Vec<String>> {
        let mut typed = Vec::new();
        for command in commands {
            // clear a line left in the input (a stray key, an earlier failed call)
            for _ in 0..8 {
                keys.press_code(BACKSPACE)?;
            }
            for c in command.chars() {
                let (code, shift) = key_for(c)
                    .ok_or_else(|| Error::new("invalid_arguments", "untypable character"))?;
                if shift {
                    keys.press_shifted(code)?;
                } else {
                    keys.press_code(code)?;
                }
            }
            keys.press_code(RETURN)?;
            pause(700);
            typed.push(command.clone());
        }
        Ok(typed)
    })();
    let closed = keys.press_code(toggle);
    pause(900);
    let typed = typed?;
    closed?;
    Ok(json!({"typed": typed, "console_closed_by_toggle": true,
        "console_reply": "not read back (no screen-text reader in the native runtime yet); check the effect with a read tool"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn commands_are_built_like_the_python_server() {
        assert_eq!(
            commands(
                "hoi4_eval_effect",
                &m(json!({"effect":"add_political_power = 50"}))
            )
            .unwrap(),
            vec!["eval_effect add_political_power = 50"]
        );
        assert_eq!(
            commands(
                "hoi4_eval_effect",
                &m(json!({"effect":"add_stability = 0.1\n","scope":"GER"}))
            )
            .unwrap(),
            vec!["eval_effect GER = { add_stability = 0.1 }"]
        );
        assert_eq!(
            commands("hoi4_fire_event", &m(json!({"event":"news.1","tag":"USA"}))).unwrap(),
            vec!["event news.1 USA"]
        );
        assert!(commands("hoi4_fire_event", &m(json!({"event":"x; quit"}))).is_err());
        assert!(commands("hoi4_console", &m(json!({"commands":["tag", "ü"]}))).is_err());
        assert!(commands("hoi4_console", &m(json!({"commands":[]}))).is_err());
        assert_eq!(
            commands("hoi4_console", &m(json!({"commands":[" time ", "pp 100"]}))).unwrap(),
            vec!["time", "pp 100"]
        );
    }

    #[test]
    fn every_listed_character_is_typable_and_tools_are_described() {
        for c in "azAZ09 _.,-=+:;'\"/()[]{}<>!?@#%&*".chars() {
            assert!(key_for(c).is_some(), "{c}");
        }
        let names: Vec<String> = tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names.len(), 4);
        assert!(names.iter().all(|n| handles(n)));
        // the read lane takes hoi4_logs (no lease); the acts need the input owner
        for t in tools() {
            let leased = t["inputSchema"]["properties"].get("lease_token").is_some();
            assert_eq!(leased, t["name"] != LOGS_TOOL);
        }
        assert_eq!(toggle_code(&m(json!({}))).unwrap(), 10);
        assert!(toggle_code(&m(json!({"toggle_key_code": 300}))).is_err());
    }
}
