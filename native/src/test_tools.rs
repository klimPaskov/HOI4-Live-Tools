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
//! on that keyboard; `toggle_key_code` chooses another). Whether the console is open is read from
//! captures of the game window before and after (screenshot.rs: the frame colour, or the change in
//! its zone). Each command is typed character by character and sent with Return; the console's
//! output area is then captured to a PNG and that image is the console's reply in the answer (the
//! runtime has no text reader: the agent reads the image; the game writes console replies to no
//! log); the console is toggled closed and the close is read back. hoi4_screenshot is here too.
use crate::{
    error::{Error, Result},
    platform::game_input::GameInput,
};
use serde_json::{json, Map, Value};
use std::path::Path;

pub const CONSOLE_ACTS: &[&str] = &[
    "hoi4_console",
    "hoi4_eval_effect",
    "hoi4_fire_event",
    CHECK_TRIGGER,
];
/// Trigger check through the console (`log` effect inside `if`, answer read from game.log).
pub const CHECK_TRIGGER: &str = "hoi4_check_trigger";
/// The console takes about 255 characters per command (Python server, trigger_check.py).
const MAX_CHECK_COMMAND: usize = 250;
pub const LOGS_TOOL: &str = "hoi4_logs";
/// ISO section key (US layout on an ISO keyboard): opened the console by hand, t179a.
pub const DEFAULT_TOGGLE: u16 = 10;
const RETURN: u16 = 36;
const BACKSPACE: u16 = 51;
const MAX_COMMAND: usize = 240;

pub fn handles(name: &str) -> bool {
    CONSOLE_ACTS.contains(&name)
        || name == LOGS_TOOL
        || name == crate::screenshot::TOOL
        || name == PLAN_PROBE
}

/// round 22 (F47 probe): the engine fields of an army's or army group's battle-plan orders that decide where a new
/// offensive attaches (test mode only; a read of the player's own orders, no input).
pub const PLAN_PROBE: &str = "hoi4_plan_probe";

const NOTE: &str = "Testing tool: open in a testing session (the default); in a campaign (fair or meta) it is refused (test_tool_not_in_campaign) and changes nothing. Campaign automation never calls it.";

/// Every testing tool, each flagged in its MCP `_meta` (`hoi4_live/test_tool`: "marking" for the
/// tools a campaign refuses, "reading" for pure reads) so a client sees it without parsing text.
pub fn tools() -> Vec<Value> {
    let mut list = described();
    for t in &mut list {
        let name = t["name"].as_str().unwrap_or("");
        let kind = if crate::session_mode::MARKING_TOOLS.contains(&name) {
            "marking"
        } else {
            "reading"
        };
        t["_meta"] = json!({ "hoi4_live/test_tool": kind });
    }
    list
}

fn described() -> Vec<Value> {
    let lease = json!({"type":"string"});
    let key = json!({"type":"integer","minimum":0,"maximum":127,"description":"virtual key code of the console key (default 10, the ISO section key; 50 is the ANSI grave key)"});
    let blind = json!({"type":"boolean","default":false,"description":"skip reading whether the console is open (only when the window cannot be captured): toggles blind, no reply image"});
    vec![
        json!({"name":"hoi4_console","description":format!("Run console commands in the game, in order: the console is opened with its key, each command typed and sent with Return, and the console closed again. Whether the console is open is read from the screen before (an open console is not toggled again) and after (the close is checked). Returns what was typed, the console's reply as an image (its output area, captured after the last command and saved under the run folder), the new error.log and game.log lines, and (in a campaign) the run mark. keep_open leaves the console open. Characters: letters, digits, space and _ . , - = + : ; ' \" / \\ | ( ) [ ] {{ }} < > ! ? @ # % & * (a quote inside a script string is written \\\", as in a script file). {NOTE}"),"inputSchema":{"type":"object","properties":{"commands":{"type":"array","items":{"type":"string","minLength":1,"maxLength":MAX_COMMAND},"minItems":1,"maxItems":30},"toggle_key_code":key,"keep_open":{"type":"boolean","default":false},"blind":blind,"request_id":{"type":"string"},"lease_token":lease},"required":["commands","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_eval_effect","description":format!("Execute an inline effect through the console: `eval_effect <scope> = {{ <effect> }}`, or without a scope on the player. Returns the command, the console's reply as an image, new error.log/game.log lines and the run mark in a campaign. {NOTE}"),"inputSchema":{"type":"object","properties":{"effect":{"type":"string","minLength":1,"maxLength":200,"description":"effect script, e.g. add_political_power = 50; a quote inside a script string is escaped as in a script file. create_unit runs only in a STATE scope (in a country scope the game logs 'create_unit -- invalid scope state'; the game's own events call it inside a state scope) and places the division INSIDE that scope state (prioritize_location does not move it to another state; a template the owner lacks logs 'Division template not found'): scope = the state where the division must stand (a state the owner controls, or with allow_spawning_on_enemy_provs = yes one the enemy holds), e.g. scope 97 (Bialystok, POL), effect create_unit = { division = \"name = \\\"L1a\\\" division_template = \\\"Dywizja Piechoty\\\"\" owner = POL prioritize_location = 281 allow_spawning_on_enemy_provs = yes }"},"scope":{"type":"string","maxLength":16,"pattern":"^[A-Za-z0-9_]+$","description":"country tag or state id; omit for the player"},"toggle_key_code":key,"blind":blind,"request_id":{"type":"string"},"lease_token":lease},"required":["effect","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_fire_event","description":format!("Fire an event through the console: `event <id> [TAG]`; then the open event windows are read (hoi4_events: title, text, options). Returns them with new error.log/game.log lines and the run mark in a campaign. {NOTE}"),"inputSchema":{"type":"object","properties":{"event":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_.]+$","description":"event id, e.g. my_mod.1"},"tag":{"type":"string","pattern":"^[A-Z][A-Z0-9]{2}$"},"wait_s":{"type":"number","minimum":0,"maximum":10,"default":1.5},"toggle_key_code":key,"blind":blind,"request_id":{"type":"string"},"lease_token":lease},"required":["event","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":CHECK_TRIGGER,"description":format!("Evaluate a trigger in the running game for a country and answer true or false per top-level condition, with the unmet ones named. Each condition is asked through the console as `eval_effect [scope = {{ ]if = {{ limit = {{ <condition> }} log = \"<tag> TRUE\" else = {{ log = \"<tag> FALSE\" }} }}`, and the answer is read from game.log (the log effect writes there); nothing else in the game changes. `trigger` is the conditions as written in a script, with or without an outer `limit = {{ }}`. A condition longer than the console takes is reported as too long (split it yourself). Only top-level conditions are asked: a false OR/AND/scope block is not yet explained by its children here (the Python server does that). Also returns the console's reply image and new error.log lines. {NOTE}"),"inputSchema":{"type":"object","properties":{"trigger":{"type":"string","minLength":1,"maxLength":6000},"scope":{"type":"string","maxLength":16,"pattern":"^[A-Za-z0-9_]+$","description":"country tag or state id; omit for the player"},"wait_s":{"type":"number","minimum":0,"maximum":20,"default":6},"toggle_key_code":key,"blind":blind,"request_id":{"type":"string"},"lease_token":lease},"required":["trigger","request_id","lease_token"],"additionalProperties":false}}),
        crate::screenshot::tool(),
        json!({"name":PLAN_PROBE,"description":format!("Read, for each battle-plan order of the named armies or army groups (the player's own, from memory, no input), the engine fields that decide where a new offensive attaches (COrderNewFrontCommand, 1.20.1 exec 0x100942a60, attach list 0x100903760): id, kind, the order's group (+0x38, by name), attach_byte (+0x269: 0 = the order itself is the attach point, else the orders named by attach_ids are), attach_ids (+0x270, count +0x27c), split (+0x340, a root's divide-among-armies flag), front_section (+0x230), divisions and children (depth 3). macOS 1.20.x layout; refused elsewhere. {NOTE}"),"inputSchema":{"type":"object","properties":{"groups":{"type":"array","items":{"type":"string","minLength":1,"maxLength":128},"minItems":1,"maxItems":12,"description":"army or army group names as hoi4_armies lists them"}},"required":["groups"],"additionalProperties":false}}),
        json!({"name":"hoi4_logs","description":"Read the game logs (error.log, game.log, system, system_debug (the GUI \"illegal position\" lines: file, line, element, container), setup, text, exceptions) of the running game's user folder: the lines written since a mark (session = when this server bound the game; console / eval / event = before the last test tool; or your own), folded so a repeated line shows once with its count, optionally filtered (grep: plain case-insensitive text). set_mark records a mark now; tail gives the last N raw lines. Pure file read, allowed in every session, never a mark.","inputSchema":{"type":"object","properties":{"log":{"type":"string","enum":crate::game_logs::LOGS,"default":"error"},"since":{"type":"string","default":"session","description":"a mark name or 'all'"},"grep":{"type":"string","maxLength":200},"limit":{"type":"integer","minimum":1,"maximum":2000,"default":100},"tail":{"type":"integer","minimum":1,"maximum":2000},"set_mark":{"type":"string","pattern":"^[A-Za-z0-9_-]+$","maxLength":64}},"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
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
        // live F12 (9 Dec): the console takes script string escapes; a create_unit division string needs \"
        '\\' => (42, false),
        '|' => (42, true),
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
            // text read-back: a `log` effect after the effect writes `<tag>_0 TRUE` to game.log
            // when the line ran (the reply read back without OCR); left out when it would not fit
            let effect = match text("request_id") {
                Some(id) => {
                    let with = format!("{effect} log = \"{}_0 TRUE\"", check_tag(id));
                    if with.len() + 40 <= MAX_COMMAND {
                        with
                    } else {
                        effect
                    }
                }
                None => effect,
            };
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
        CHECK_TRIGGER => {
            let tag = check_tag(text("request_id").unwrap_or(""));
            let scope = text("scope");
            if scope.is_some_and(|s| {
                s.is_empty()
                    || s.len() > 16
                    || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            }) {
                return Err(Error::new("invalid_arguments", "scope: a tag or state id"));
            }
            let plan = check_plan(text("trigger").unwrap_or(""), scope, &tag)?;
            plan.iter().filter_map(|c| c.command.clone()).collect()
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

/// One top-level condition of a trigger check.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub n: usize,
    pub condition: String,
    /// None when the condition is too long for the console.
    pub command: Option<String>,
}

/// The answer tag of one request: stable for a retry of the same request id.
pub fn check_tag(request_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(request_id.as_bytes());
    format!("HLT{:02x}{:x}", h[0], h[1] >> 4)
}

fn render(e: &crate::script::Entry) -> String {
    use crate::script::Val;
    let val = match &e.val {
        Val::Scalar(s) if s.contains(' ') || s.is_empty() => format!("\"{s}\""),
        Val::Scalar(s) => s.clone(),
        Val::Block(children) => {
            let inner: Vec<String> = children.iter().map(render).collect();
            if inner.is_empty() {
                "{ }".into()
            } else {
                format!("{{ {} }}", inner.join(" "))
            }
        }
    };
    match (e.key.is_empty(), e.op.is_empty()) {
        (true, _) => val,
        (false, true) => e.key.clone(),
        (false, false) => format!("{} {} {val}", e.key, e.op),
    }
}

/// The top-level conditions of a trigger (an outer `limit = { }` unwrapped), each as one console
/// command that logs `<tag>_<n> TRUE|FALSE` to game.log.
pub fn check_plan(trigger: &str, scope: Option<&str>, tag: &str) -> Result<Vec<Check>> {
    let mut entries = crate::script::parse(trigger);
    if entries.len() == 1 && entries[0].key == "limit" {
        entries = entries[0].val.block().to_vec();
    }
    let entries: Vec<_> = entries.into_iter().filter(|e| !e.key.is_empty()).collect();
    if entries.is_empty() {
        return Err(Error::new("trigger_syntax", "the trigger has no condition"));
    }
    if entries.len() > 30 {
        return Err(Error::new(
            "invalid_arguments",
            "at most 30 top-level conditions per call",
        ));
    }
    Ok(entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let n = i + 1;
            let condition = render(e);
            let inner = format!(
                "if = {{ limit = {{ {condition} }} log = \"{tag}_{n} TRUE\" else = {{ log = \"{tag}_{n} FALSE\" }} }}"
            );
            let command = match scope {
                Some(s) => format!("eval_effect {s} = {{ {inner} }}"),
                None => format!("eval_effect {inner}"),
            };
            let fits = command.len() <= MAX_CHECK_COMMAND && command.chars().all(|c| key_for(c).is_some());
            Check {
                n,
                condition,
                command: fits.then_some(command),
            }
        })
        .collect())
}

/// {n: answer} from game.log lines: the `log` effect's line ends with `<tag>_<n> TRUE|FALSE` (a
/// console echo of the command carries more text after it and is not counted).
pub fn check_answers(lines: &[String], tag: &str) -> std::collections::BTreeMap<usize, bool> {
    let mut out = std::collections::BTreeMap::new();
    let prefix = format!("{tag}_");
    for line in lines {
        let t = line.trim_end();
        let Some(at) = t.rfind(&prefix) else { continue };
        let rest = &t[at + prefix.len()..];
        let mut parts = rest.split(' ');
        let (Some(n), Some(v), None) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if !t[..at].trim_end().ends_with(':') {
            continue;
        }
        if let (Ok(n), "TRUE" | "FALSE") = (n.parse::<usize>(), v) {
            out.insert(n, v == "TRUE");
        }
    }
    out
}

/// The answer of a trigger check from the plan and the answers found.
pub fn check_result(plan: &[Check], answers: &std::collections::BTreeMap<usize, bool>) -> Value {
    let rows: Vec<Value> = plan
        .iter()
        .map(|c| {
            let result = answers.get(&c.n).copied();
            let note = if c.command.is_none() {
                Some("too long for the console (or a character it cannot type): split it")
            } else if result.is_none() {
                Some("no answer in game.log (a trigger the game does not know, or the wrong scope; see errors)")
            } else {
                None
            };
            json!({"condition": c.condition, "result": result, "note": note})
        })
        .collect();
    let results: Vec<Option<bool>> = plan.iter().map(|c| answers.get(&c.n).copied()).collect();
    let overall = if results.contains(&Some(false)) {
        Some(false)
    } else if results.iter().all(|r| *r == Some(true)) {
        Some(true)
    } else {
        None
    };
    json!({
        "result": overall,
        "unmet": rows.iter().filter(|r| r["result"] == json!(false)).cloned().collect::<Vec<_>>(),
        "unknown": rows.iter().filter(|r| r["result"].is_null()).cloned().collect::<Vec<_>>(),
        "conditions": rows,
    })
}

/// The log mark a console tool sets before it types.
pub fn mark_name(name: &str) -> &'static str {
    match name {
        CHECK_TRIGGER => "check",
        "hoi4_eval_effect" => "eval",
        "hoi4_fire_event" => "event",
        _ => "console",
    }
}

/// The game frame the console tools read (the verified input geometry).
const GAME: (u32, u32) = (1920, 1080);

/// What the console looked like around one call (all read from captures of the game window).
#[derive(Debug, Default)]
struct Seen {
    open_before: Option<bool>,
    opened_by: &'static str,
    open_after: Option<bool>,
    reply_file: Option<String>,
    reply_rect: Option<[i64; 4]>,
}

/// Open the console (unless it is already open), type every command with Return, capture the
/// console's reply area to a PNG under `<run>/screenshots/`, and close it again (unless
/// `keep_open`). Whether the console is open is read from captures before and after: the frame
/// colour, or, when a dark panel hides the frame, the change the toggle made in the console's
/// zone. A toggle with no visible effect stops the call before any character is typed (typed
/// into a closed console, characters would be hotkeys). `blind` skips the reads (no Screen
/// Recording permission) and toggles twice as before: the caller then owns the risk.
pub(crate) fn type_commands(
    keys: &dyn GameInput,
    toggle: u16,
    commands: &[String],
    run: &Path,
    keep_open: bool,
    blind: bool,
) -> Result<Value> {
    use crate::screenshot::{console_rect, console_region, zone_change, Rgb, BLIND_CHANGE};
    let pause = |ms: u64| crate::phase::sleep(std::time::Duration::from_millis(ms));
    let grab = || Rgb::from_capture(&keys.capture(GAME)?, GAME);
    let mut seen = Seen::default();
    let mut before = None;
    if blind {
        keys.press_code(toggle)?;
        pause(1100);
        seen.opened_by = "blind toggle (not read)";
    } else {
        let first = grab().map_err(|e| {
            Error::new(
                "console_state_unreadable",
                format!("the game window could not be captured ({}: {}), so whether the console is open is unknown; nothing was typed. blind=true types without the check", e.code, e.message),
            )
        })?;
        let open = console_rect(&first).is_some();
        seen.open_before = Some(open);
        if open {
            seen.opened_by = "already open";
            before = Some(first);
        } else {
            keys.press_code(toggle)?;
            // the console slides in over about a second; keys during the slide are dropped
            pause(1100);
            let now = grab()?;
            if console_rect(&now).is_some() {
                seen.opened_by = "toggle, frame seen";
            } else if zone_change(&first, &now) >= BLIND_CHANGE {
                seen.opened_by = "toggle, frame not seen but the console zone changed";
            } else {
                return Err(Error::new(
                    "console_not_open",
                    format!("the console key (code {toggle}) was pressed once and the console did not appear (no frame, no change in its zone); nothing was typed. Another key code (toggle_key_code), an open panel or a mod's window may be the cause; check with hoi4_screenshot before calling again"),
                ));
            }
            before = Some(now);
        }
    }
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
    // the console's own reply: its output area, kept as a file (the image goes to the agent)
    let reply = if blind { None } else { grab().ok() };
    if let Some(img) = &reply {
        let rect = console_region(img);
        if let Ok(part) = img.crop(rect) {
            if let Ok(path) =
                crate::screenshot::save(run, "console_reply", &crate::screenshot::png(&part))
            {
                seen.reply_file = Some(path.display().to_string());
                seen.reply_rect = Some(rect);
            }
        }
    }
    let closed = if keep_open {
        Ok(())
    } else {
        close(
            keys,
            toggle,
            blind,
            reply.as_ref().or(before.as_ref()),
            &mut seen,
        )
    };
    let typed = typed?;
    closed?;
    if keep_open {
        seen.open_after = reply.as_ref().map(|i| console_rect(i).is_some());
    }
    Ok(json!({"typed": typed,
        "console": {"open_before": seen.open_before, "opened_by": seen.opened_by,
            "open_after": seen.open_after, "kept_open": keep_open},
        "console_reply": {"file": seen.reply_file, "rect": seen.reply_rect,
            "how": if seen.reply_file.is_some() { "the console's output area captured after the last command; the image is attached to this answer" } else { "not captured (blind, or the capture failed)" }}}))
}

/// Close the console and read that it closed: toggle, then check the frame is gone (or the zone
/// changed back when the frame was never seen); one more toggle if it is still there.
fn close(
    keys: &dyn GameInput,
    toggle: u16,
    blind: bool,
    open_image: Option<&crate::screenshot::Rgb>,
    seen: &mut Seen,
) -> Result<()> {
    use crate::screenshot::{console_rect, zone_change, Rgb, BLIND_CHANGE};
    let pause = |ms: u64| crate::phase::sleep(std::time::Duration::from_millis(ms));
    let grab = || Rgb::from_capture(&keys.capture(GAME)?, GAME);
    for attempt in 0..2 {
        keys.press_code(toggle)?;
        pause(900);
        if blind {
            return Ok(());
        }
        let Ok(now) = grab() else {
            return Ok(());
        };
        let frame = console_rect(&now).is_some();
        let changed = open_image.is_some_and(|o| zone_change(o, &now) >= BLIND_CHANGE);
        let framed_before = open_image.is_some_and(|o| console_rect(o).is_some());
        let shut = if framed_before {
            !frame
        } else {
            changed && !frame
        };
        if shut {
            seen.open_after = Some(false);
            return Ok(());
        }
        if attempt == 1 {
            seen.open_after = Some(true);
        }
    }
    Err(Error::new(
        "console_not_closed",
        "the console still shows after two toggles; close it by hand (or with hoi4_console keep_open) before any other input",
    ))
}

/// live A8 (pure): the country a console `tag XXX` command switches to (the last such command), else None.
pub fn switch_target(commands: &[String]) -> Option<String> {
    commands.iter().rev().find_map(|c| {
        let mut w = c.split_whitespace();
        match (w.next(), w.next(), w.next()) {
            (Some(k), Some(t), None)
                if k.eq_ignore_ascii_case("tag")
                    && t.len() == 3
                    && t.bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) =>
            {
                Some(t.to_string())
            }
            _ => None,
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_console_tag_command_names_the_country_switched_to() {
        // live A8 (9 Dec, w14a): `tag POL` switched the country; the controller epoch must follow it
        assert_eq!(
            super::switch_target(&["tag POL".into()]),
            Some("POL".into())
        );
        assert_eq!(super::switch_target(&["tag".into()]), None);
        assert_eq!(super::switch_target(&["event news.24 ENG".into()]), None);
    }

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
    fn trigger_checks_ask_each_top_level_condition_and_read_their_log_lines() {
        let tag = check_tag("req-1");
        assert_eq!(tag, check_tag("req-1"));
        assert_eq!(tag.len(), 6);
        let plan = check_plan(
            "limit = { has_war = yes NOT = { is_in_faction = yes } date > 1937.1.1 }",
            Some("GER"),
            &tag,
        )
        .unwrap();
        assert_eq!(plan.len(), 3);
        assert_eq!(plan[1].condition, "NOT = { is_in_faction = yes }");
        assert_eq!(plan[2].condition, "date > 1937.1.1");
        assert_eq!(
            plan[0].command.as_deref().unwrap(),
            format!("eval_effect GER = {{ if = {{ limit = {{ has_war = yes }} log = \"{tag}_1 TRUE\" else = {{ log = \"{tag}_1 FALSE\" }} }} }}")
        );
        let long = format!("has_country_flag = {}", "x".repeat(300));
        assert!(check_plan(&long, None, &tag).unwrap()[0].command.is_none());
        assert!(check_plan("", None, &tag).is_err());
        let lines = vec![
            format!("[13:01:02][1936.01.01.12][effectbase.cpp:1783]: {tag}_1 TRUE"),
            format!("[13:01:02][1936.01.01.12][effectbase.cpp:1783]: {tag}_2 FALSE"),
            format!("[13:01:02] echo: log = \"{tag}_3 TRUE\" else"),
            "[13:01:02][x]: HLT000_3 TRUE".to_string(),
        ];
        let answers = check_answers(&lines, &tag);
        assert_eq!(answers.len(), 2);
        let r = check_result(&plan, &answers);
        assert_eq!(r["result"], false);
        assert_eq!(r["unmet"][0]["condition"], "NOT = { is_in_faction = yes }");
        assert_eq!(r["unknown"].as_array().unwrap().len(), 1);
        let eval = commands(
            "hoi4_eval_effect",
            &m(json!({"effect":"add_political_power = 100","request_id":"req-1"})),
        )
        .unwrap();
        assert_eq!(
            eval[0],
            format!("eval_effect add_political_power = 100 log = \"{tag}_0 TRUE\"")
        );
        assert_eq!(
            check_answers(&[format!("[t][d][effectbase.cpp:1]: {tag}_0 TRUE")], &tag).get(&0),
            Some(&true)
        );
        let built = commands(
            CHECK_TRIGGER,
            &m(json!({"trigger":"has_war = yes","request_id":"req-1"})),
        )
        .unwrap();
        assert_eq!(built.len(), 1);
    }

    #[test]
    fn a_create_unit_with_an_escaped_division_string_is_typable() {
        // live F12 (9 Dec, L1 setup): '\\' was refused, so no enemy division could be placed for the landing bed
        let effect = r#"create_unit = { division = "name = \"L1a\" division_template = \"Infantry Division\"" owner = POL prioritize_location = 3281 }"#;
        let built = commands(
            "hoi4_eval_effect",
            &m(json!({"effect": effect, "scope": "POL"})),
        )
        .unwrap();
        assert_eq!(built, vec![format!("eval_effect POL = {{ {effect} }}")]);
        assert!(typable(&built[0]).is_ok());
        assert_eq!(key_for('\\'), Some((42, false)));
    }

    #[test]
    fn every_listed_character_is_typable_and_tools_are_described() {
        for c in "azAZ09 _.,-=+:;'\"/\\|()[]{}<>!?@#%&*".chars() {
            assert!(key_for(c).is_some(), "{c}");
        }
        let names: Vec<String> = tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names.len(), 7);
        assert!(names.iter().all(|n| handles(n)));
        // the read lane takes hoi4_logs (no lease); the acts need the input owner
        for t in tools() {
            let leased = t["inputSchema"]["properties"].get("lease_token").is_some();
            assert_eq!(
                leased,
                t["name"] != LOGS_TOOL
                    && t["name"] != crate::screenshot::TOOL
                    && t["name"] != PLAN_PROBE
            );
        }
        for t in tools() {
            let kind = t["_meta"]["hoi4_live/test_tool"].as_str().unwrap();
            let marking = crate::session_mode::MARKING_TOOLS.contains(&t["name"].as_str().unwrap());
            assert_eq!(kind, if marking { "marking" } else { "reading" });
        }
        assert_eq!(toggle_code(&m(json!({}))).unwrap(), 10);
        assert!(toggle_code(&m(json!({"toggle_key_code": 300}))).is_err());
    }
}
