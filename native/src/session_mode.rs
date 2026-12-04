//! The two session kinds (the owner, 4 Dec 2026): TESTING is the default, CAMPAIGN only when a
//! campaign was started.
//!
//! TESTING: every session starts here. Every tool is open, the test tools included (console,
//! effects, events, logs, screenshots); no FAIR/META guard is consulted and no plan is needed:
//! attach to a running game, read and act.
//!
//! CAMPAIGN: a standing plan exists in the run directory (`Commands::plan_path`; written by
//! `hoi4_plan` or `hoi4-live play`) and does not declare `mode: "test"`. Its mode picks the rules
//! (`meta`, else FAIR; see fair_guard.rs). The FAIR/META guard is consulted only here.
//!
//! In a campaign the test tools stay allowed on the agent's explicit request, and each use is a
//! RUN MARK: one JSON line in `<run dir>/test_marks.jsonl` (tool, wall time, game date, the
//! command), shown by `hoi4_session`, the report's reader and the scorecard. A marked run is never
//! FAIR/META bar evidence and never a FAIR showcase. Campaign automation (the plan runner, the
//! autopilot, learned skills run by the executor) never reaches a MARKING test tool: its calls run
//! inside `automation(..)` and a marking tool refuses there (`test_tool_not_for_automation`). The
//! READING test tools (screenshot, logs) show only what the player's own screen and the game's
//! own log files show, no hidden information: they are allowed in every session, FAIR and META
//! campaigns included, to the agent, the campaign reviewer and the executor's steps alike, and
//! they never mark the run.
//!
//! Portable: no OS-specific code; the platform adapters call `guard_test_tool` at the top of
//! each test tool.
use crate::error::{Error, Result};
use serde_json::{json, Value};
use std::cell::Cell;
use std::path::{Path, PathBuf};

/// Test tools whose use in a campaign marks the run (they change the game outside the rules).
pub const MARKING_TOOLS: &[&str] = &[
    "hoi4_console",
    "hoi4_eval_effect",
    "hoi4_fire_event",
    "hoi4_check_trigger",
];
/// Test tools that only read (logs, screenshots: what the player's own screen and the game's log
/// files show): allowed in every session and inside campaign automation, never a mark.
pub const READING_TOOLS: &[&str] = &["hoi4_logs", "hoi4_screenshot"];
/// The mark file in the run directory.
pub const MARK_FILE: &str = "test_marks.jsonl";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Testing,
    Campaign,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub kind: Kind,
    /// "fair" or "meta" in a campaign; None in testing.
    pub rules: Option<&'static str>,
    pub plan: Option<PathBuf>,
}

/// The plan's declared mode, read the way fair_guard and the plan lint read it.
pub fn plan_mode(plan: &Value) -> Option<String> {
    ["_validator", "_meta", "run_spec", "_run_spec"]
        .iter()
        .find_map(|k| plan[*k]["mode"].as_str())
        .map(|m| m.trim().to_ascii_lowercase())
        .filter(|m| !m.is_empty())
}

/// Whether a declared mode is the testing mode (a plan run only to exercise the executor).
pub fn is_test_mode(mode: &str) -> bool {
    matches!(
        mode.trim().to_ascii_lowercase().as_str(),
        "test" | "testing"
    )
}

/// The session kind from the plan alone (pure).
pub fn of_plan(plan: Option<&Value>) -> (Kind, Option<&'static str>) {
    let Some(plan) = plan.filter(|p| p.is_object()) else {
        return (Kind::Testing, None);
    };
    match plan_mode(plan) {
        Some(m) if is_test_mode(&m) => (Kind::Testing, None),
        Some(m) if m == "meta" => (Kind::Campaign, Some("meta")),
        _ => (Kind::Campaign, Some("fair")),
    }
}

/// The session of a run: CAMPAIGN only when the standing plan file exists, is a JSON object and
/// does not declare the testing mode. An unreadable plan file counts as a campaign (FAIR): a
/// half-written plan never lifts the rules.
pub fn of(plan_path: Option<&Path>) -> Session {
    let Some(path) = plan_path else {
        return Session {
            kind: Kind::Testing,
            rules: None,
            plan: None,
        };
    };
    if !path.is_file() {
        return Session {
            kind: Kind::Testing,
            rules: None,
            plan: None,
        };
    }
    let parsed = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let (kind, rules) = match parsed.as_ref() {
        Some(plan) if plan.is_object() => of_plan(Some(plan)),
        _ => (Kind::Campaign, Some("fair")),
    };
    Session {
        kind,
        rules,
        plan: Some(path.to_path_buf()),
    }
}

thread_local! {
    static AUTOMATION: Cell<u32> = const { Cell::new(0) };
}

/// Run `f` as campaign automation (the plan runner's and the autopilot's tool calls): a test tool
/// called inside refuses.
pub fn automation<T>(f: impl FnOnce() -> T) -> T {
    struct Leave;
    impl Drop for Leave {
        fn drop(&mut self) {
            AUTOMATION.with(|a| a.set(a.get().saturating_sub(1)));
        }
    }
    AUTOMATION.with(|a| a.set(a.get() + 1));
    let _leave = Leave;
    f()
}

pub fn in_automation() -> bool {
    AUTOMATION.with(|a| a.get() > 0)
}

/// The entry check of every test tool: refused inside automation; in a campaign a marking tool
/// writes the run mark BEFORE any input (a failed call may still have typed) and returns it, so
/// the tool can put it in its answer. `game_date` is the caller's fresh read ("1936.1.1.12"), or
/// None when it could not be read.
pub fn guard_test_tool(
    name: &str,
    args: &Value,
    directory: &Path,
    plan_path: Option<&Path>,
    game_date: Option<String>,
) -> Result<Option<Value>> {
    if in_automation() && !READING_TOOLS.contains(&name) {
        return Err(Error::new(
            "test_tool_not_for_automation",
            format!(
                "{name} is a test tool: campaign automation (the plan runner, the autopilot) never \
                 calls it; only the agent's own explicit request may, and in a campaign that marks \
                 the run"
            ),
        ));
    }
    if !MARKING_TOOLS.contains(&name) {
        return Ok(None);
    }
    let session = of(plan_path);
    if session.kind != Kind::Campaign {
        return Ok(None);
    }
    let mark = json!({
        "tool": name,
        "unix_ms": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        "game_date": game_date,
        "rules": session.rules,
        "request": summary(args),
    });
    append(directory, &mark)?;
    eprintln!("[run_mark] {mark}");
    Ok(Some(json!({
        "marked": true,
        "mark": mark,
        "meaning": "this campaign is no longer a clean FAIR/META run: never bar evidence, never a FAIR showcase",
        "file": MARK_FILE,
    })))
}

/// What the call asked, without the lease token.
fn summary(args: &Value) -> Value {
    let mut v = args.clone();
    if let Some(o) = v.as_object_mut() {
        o.remove("lease_token");
    }
    v
}

fn append(directory: &Path, mark: &Value) -> Result<()> {
    use std::io::Write;
    let path = directory.join(MARK_FILE);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| {
            Error::new(
                "run_mark_unwritable",
                format!("the run mark could not be written, nothing was sent: {e}"),
            )
        })?;
    writeln!(file, "{mark}").map_err(|e| {
        Error::new(
            "run_mark_unwritable",
            format!("the run mark could not be written, nothing was sent: {e}"),
        )
    })
}

/// Every mark of the run directory, oldest first (unreadable lines skipped).
pub fn marks(directory: &Path) -> Vec<Value> {
    std::fs::read_to_string(directory.join(MARK_FILE))
        .map(|t| {
            t.lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// `hoi4_session`: the session kind, its rules and the run's marks.
pub fn status(directory: Option<&Path>, plan_path: Option<&Path>) -> Value {
    let session = of(plan_path);
    let marks = directory.map(marks).unwrap_or_default();
    let kind = match session.kind {
        Kind::Testing => "testing",
        Kind::Campaign => "campaign",
    };
    json!({
        "session": kind,
        "rules": session.rules,
        "plan": session.plan.as_ref().map(|p| p.display().to_string()),
        "guard": if session.kind == Kind::Campaign { "the FAIR/META guard applies to direct calls and the executor" } else { "none: testing mode, every tool open, no FAIR/META refusal" },
        "test_tools": {"marking": MARKING_TOOLS, "reading": READING_TOOLS},
        // a clean FAIR/META run is a campaign's property: null (not applicable) in testing
        "clean_run": (session.kind == Kind::Campaign).then_some(marks.is_empty()),
        "marked": !marks.is_empty(),
        "marks": marks,
        "how_a_campaign_starts": "a standing plan in the run directory (hoi4_plan or hoi4-live play); a plan with mode \"test\" stays a testing session",
    })
}

/// A live-checkable proof of the automation refusal: the same guard every test tool calls, run
/// inside the automation scope the plan runner and the autopilot use. Changes nothing, types
/// nothing and writes no mark (the guard refuses before it reads the session).
pub fn probe_automation() -> Value {
    let refused = automation(|| {
        guard_test_tool(
            "hoi4_console",
            &json!({"commands": ["probe"]}),
            Path::new("/nonexistent-probe"),
            None,
            None,
        )
    });
    match refused {
        Err(e) => {
            json!({"probe": "hoi4_console from the automation scope", "refused": true, "error": e})
        }
        Ok(_) => {
            json!({"probe": "hoi4_console from the automation scope", "refused": false, "error": null})
        }
    }
}

pub fn tool() -> Value {
    json!({"name":"hoi4_session","description":"Which kind of session this is. TESTING (the default: no standing plan, or a plan with mode \"test\"): every tool is open, the console and the other test tools included, and no FAIR/META rule is checked. CAMPAIGN (a standing plan exists: hoi4_plan or hoi4-live play): the plan's rules (FAIR unless it says meta) are checked on every action; the marking test tools (hoi4_console, hoi4_eval_effect, hoi4_fire_event, hoi4_check_trigger) stay allowed on your explicit request but each use marks the run (test_marks.jsonl in the run directory: tool, time, game date, command) and a marked run is never a clean FAIR/META run; the reading test tools (hoi4_screenshot, hoi4_logs) show only the player's own screen and the game's logs, are allowed in every session and never mark. Returns session, rules, plan, clean_run (null outside a campaign) and the marks. probe_automation:true instead runs the test-tool guard inside the automation scope the executor uses and returns its refusal (test_tool_not_for_automation): proof that campaign automation cannot reach a marking test tool (reading ones it may use); it changes nothing. Pure read.","inputSchema":{"type":"object","properties":{"probe_automation":{"type":"boolean"}},"additionalProperties":false},"annotations":{"readOnlyHint":true}})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("session_mode_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn no_plan_is_testing_and_a_plan_is_a_campaign() {
        assert_eq!(of(None).kind, Kind::Testing);
        let d = dir("kind");
        let plan = d.join("plan.json");
        assert_eq!(of(Some(&plan)).kind, Kind::Testing);
        std::fs::write(&plan, r#"{"_meta":{"tag":"GER"}}"#).unwrap();
        let s = of(Some(&plan));
        assert_eq!((s.kind, s.rules), (Kind::Campaign, Some("fair")));
        std::fs::write(&plan, r#"{"_meta":{"mode":"META"}}"#).unwrap();
        assert_eq!(of(Some(&plan)).rules, Some("meta"));
        std::fs::write(&plan, r#"{"run_spec":{"mode":"test"}}"#).unwrap();
        assert_eq!(of(Some(&plan)).kind, Kind::Testing);
        std::fs::write(&plan, "{half").unwrap();
        assert_eq!(of(Some(&plan)).kind, Kind::Campaign);
    }

    #[test]
    fn testing_never_marks_and_a_campaign_marks_each_marking_tool() {
        let d = dir("mark");
        let plan = d.join("plan.json");
        let args = json!({"commands":["tag"],"lease_token":"secret"});
        assert!(
            guard_test_tool("hoi4_console", &args, &d, Some(&plan), None)
                .unwrap()
                .is_none()
        );
        assert!(marks(&d).is_empty());
        std::fs::write(&plan, r#"{"_meta":{"tag":"GER"}}"#).unwrap();
        assert!(
            guard_test_tool("hoi4_logs", &json!({}), &d, Some(&plan), None)
                .unwrap()
                .is_none()
        );
        let m = guard_test_tool(
            "hoi4_console",
            &args,
            &d,
            Some(&plan),
            Some("1936.1.2.3".into()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(m["mark"]["tool"], "hoi4_console");
        let all = marks(&d);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0]["game_date"], "1936.1.2.3");
        assert!(all[0]["request"].get("lease_token").is_none());
        let s = status(Some(&d), Some(&plan));
        assert_eq!(s["session"], "campaign");
        assert_eq!(s["clean_run"], false);
        // testing: no claim about a clean run either way
        let t = status(Some(&d), None);
        assert_eq!(t["session"], "testing");
        assert!(t["clean_run"].is_null());
    }

    #[test]
    fn the_automation_probe_shows_the_refusal() {
        let p = probe_automation();
        assert_eq!(p["refused"], true);
        assert_eq!(p["error"]["code"], "test_tool_not_for_automation");
        assert!(!in_automation());
    }

    #[test]
    fn a_screenshot_or_a_log_read_never_marks_a_fair_or_meta_campaign_even_from_automation() {
        let d = dir("reads");
        let plan = d.join("plan.json");
        for meta in [r#"{"_meta":{"tag":"GER"}}"#, r#"{"_meta":{"mode":"META"}}"#] {
            std::fs::write(&plan, meta).unwrap();
            for tool in READING_TOOLS {
                assert!(guard_test_tool(tool, &json!({}), &d, Some(&plan), None)
                    .unwrap()
                    .is_none());
                assert!(
                    automation(|| guard_test_tool(tool, &json!({}), &d, Some(&plan), None))
                        .unwrap()
                        .is_none()
                );
            }
            assert!(marks(&d).is_empty());
            assert_eq!(status(Some(&d), Some(&plan))["clean_run"], true);
        }
        // a marking tool from automation is still refused, and marks nothing
        let refused =
            automation(|| guard_test_tool("hoi4_console", &json!({}), &d, Some(&plan), None));
        assert_eq!(refused.unwrap_err().code, "test_tool_not_for_automation");
        assert!(marks(&d).is_empty());
    }

    #[test]
    fn automation_never_reaches_a_test_tool() {
        let d = dir("auto");
        let refused = automation(|| guard_test_tool("hoi4_console", &json!({}), &d, None, None));
        assert_eq!(refused.unwrap_err().code, "test_tool_not_for_automation");
        assert!(!in_automation());
        assert!(guard_test_tool("hoi4_console", &json!({}), &d, None, None).is_ok());
    }
}
