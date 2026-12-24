//! The session kinds. BREAKING CHANGE (bridge c9; the owner's directive: "Keep broad
//! diagnostic access limited to explicitly enabled, owned single-player test sessions"): TESTING is
//! no longer the default. A session with no standing plan is PLAY unless test mode is switched on.
//! Roll back to the old default with the one switch below (bridge-1209/BREAKING-test-mode.md).
//!
//! PLAY (the default without a plan): the player's own view. Observation is limited to what the
//! player's interface shows (visibility.rs), the console-style test tools refuse
//! (`test_mode_required`), no FAIR/META rule is checked (no plan names one), ordinary actions work.
//!
//! TESTING (explicit opt-in): every tool is open, the test tools included (console, effects,
//! events, logs, screenshots), every observation unrestricted; no FAIR/META guard. On only by one
//! of: the environment variable `HOI4_TEST_MODE` (1, true, on, yes), the key `"test_mode": true` in
//! `<run dir>/session.json`, or a standing plan that declares `mode: "test"`. The switch is logged
//! once per process (stderr `[session_mode]` and `<run dir>/session_mode.jsonl`) and shown by
//! `hoi4_session`.
//!
//! CAMPAIGN: a standing plan exists in the run directory (`Commands::plan_path`; written by
//! `hoi4_plan` or `hoi4-live play`) and does not declare `mode: "test"`. Its mode picks the rules
//! (`meta`, else FAIR; see fair_guard.rs). The FAIR/META guard is consulted only here.
//!
//! In a campaign (FAIR or META) every test tool refuses (`test_tool_not_in_campaign`, live zs c5,
//! 10 Dec): no console, effect, event, trigger probe, save edit or test plan, and the run's clean
//! mark is left as it was. A RUN MARK (one JSON line in `<run dir>/test_marks.jsonl`) is written
//! when a run directory has been a TESTING session (`testing_session`) and by the older servers;
//! a marked run is never FAIR/META bar evidence and never a FAIR showcase. Campaign automation
//! (the plan runner, the autopilot, learned skills run by the executor) never reaches a test tool:
//! its calls run inside `automation(..)` and a test tool refuses there
//! (`test_tool_not_for_automation`).
//!
//! Portable: no OS-specific code; the platform adapters call `guard_test_tool` at the top of
//! each test tool.
use crate::error::{Error, Result};
use serde_json::{json, Value};
use std::cell::Cell;
use std::path::{Path, PathBuf};

/// Test tools that change the game outside the rules: refused in a campaign (F80, live zs c5).
pub const MARKING_TOOLS: &[&str] = &[
    "hoi4_console",
    "hoi4_eval_effect",
    "hoi4_fire_event",
    "hoi4_check_trigger",
    "hoi4_plan_probe",
];
/// Test tools that run other test tools (the test-plan runner, `hoi4_test`): refused in PLAY and to automation like
/// a marking tool, never a mark of their own (each step they take is a tool call with its own guard and mark).
pub const RUNNING_TOOLS: &[&str] = &["hoi4_test"];
/// Test tools that write a marked COPY of a game file (`hoi4_save_edit`, LT-3): refused in PLAY, to automation and in
/// a CAMPAIGN (never in a fair campaign); only a testing session may call them.
pub const COPY_TOOLS: &[&str] = &["hoi4_save_edit"];
/// Test tools that read what no screen of the game shows (`hoi4_flags`): refused in PLAY, to automation and in a
/// CAMPAIGN like a copying tool; they change nothing and mark nothing.
pub const HIDDEN_READS: &[&str] = &["hoi4_flags"];
/// Test tools that only read (logs, screenshots): allowed in every session, never a mark.
pub const READING_TOOLS: &[&str] = &["hoi4_logs", "hoi4_screenshot"];
/// The mark file in the run directory.
pub const MARK_FILE: &str = "test_marks.jsonl";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// No plan, no test opt-in: the player's own view (the default since bridge c9).
    Play,
    /// Explicitly switched on: everything open.
    Testing,
    Campaign,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub kind: Kind,
    /// "fair" or "meta" in a campaign; None otherwise.
    pub rules: Option<&'static str>,
    pub plan: Option<PathBuf>,
    /// Where test mode came from (TESTING only): "env HOI4_TEST_MODE", "config session.json test_mode",
    /// "plan mode test".
    pub test_source: Option<&'static str>,
}

/// The environment switch for test mode.
pub const TEST_MODE_ENV: &str = "HOI4_TEST_MODE";
/// The run directory's session config file and its key.
pub const SESSION_CONFIG: &str = "session.json";
/// live window 9b: `<run dir>/session.json` is also the owned-session file the server opens with
/// `--session`; writing `{"test_mode": true}` over it made the next start fail ("missing field `game`", "--mac-input
/// requires an open owned session", "native server exited (1)"). Test mode has its own file; a `test_mode` key added
/// to session.json (never a replaced file) is still read.
pub const TEST_MODE_FILE: &str = "test_mode.json";
pub const TEST_MODE_KEY: &str = "test_mode";

fn truthy(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "on" | "yes"
    )
}

/// Where test mode is switched on, from the environment value and the run directory's config
/// (pure: the caller reads both). None = not switched on.
pub fn test_opt_in(env: Option<&str>, config: Option<&Value>) -> Option<&'static str> {
    if env.is_some_and(truthy) {
        return Some("env HOI4_TEST_MODE");
    }
    if config.is_some_and(|c| c[TEST_MODE_KEY].as_bool() == Some(true)) {
        return Some("config session.json test_mode");
    }
    None
}

/// The run directory's test-mode switch files (pure): `test_mode.json` first, then a `test_mode` key in session.json.
pub fn file_opt_in(
    test_mode_file: Option<&Value>,
    session: Option<&Value>,
) -> Option<&'static str> {
    if test_mode_file.is_some_and(|c| c[TEST_MODE_KEY].as_bool() == Some(true)) {
        return Some("config test_mode.json");
    }
    test_opt_in(None, session)
}

/// The opt-in of this process: the environment, then `<directory>/session.json`.
fn opt_in_here(directory: Option<&Path>) -> Option<&'static str> {
    let env = std::env::var(TEST_MODE_ENV).ok();
    let file = |name: &str| {
        directory
            .and_then(|d| std::fs::read(d.join(name)).ok())
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    };
    let source = test_opt_in(env.as_deref(), None)
        .or_else(|| file_opt_in(file(TEST_MODE_FILE).as_ref(), file(SESSION_CONFIG).as_ref()));
    if let Some(src) = source {
        log_once(src, directory);
    }
    source
}

/// Log the test-mode switch once per process, source and run directory.
fn log_once(source: &'static str, directory: Option<&Path>) {
    type Seen = Vec<(&'static str, Option<PathBuf>)>;
    static LOGGED: std::sync::Mutex<Seen> = std::sync::Mutex::new(Vec::new());
    let mut seen = LOGGED.lock().unwrap_or_else(|p| p.into_inner());
    let key = (source, directory.map(Path::to_path_buf));
    if seen.contains(&key) {
        return;
    }
    seen.push(key);
    let line = json!({"event":"test_mode_on","source":source,"unix_ms":std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)});
    eprintln!("[session_mode] {line}");
    if let Some(d) = directory {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(d.join("session_mode.jsonl"))
        {
            let _ = writeln!(f, "{line}");
        }
        mark_testing(d, source);
    }
}

/// Review 1210 finding 1/2: time spent in TESTING marks the run directory for good (one `testing_session` line in
/// test_marks.jsonl), so a later campaign in the same directory is never a clean run.
pub const TESTING_MARK: &str = "testing_session";

fn mark_testing(directory: &Path, source: &str) {
    if !directory.is_dir() || marks(directory).iter().any(|m| m["tool"] == TESTING_MARK) {
        return;
    }
    let mark = json!({
        "tool": TESTING_MARK,
        "unix_ms": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0),
        "game_date": null,
        "rules": null,
        "request": {"source": source},
    });
    let _ = append(directory, &mark);
}

/// Review 1210 finding 1: a run directory that has been a campaign stays one (this file is written the first time
/// the session reads as a campaign; it is never removed by the runtime).
pub const CAMPAIGN_LATCH: &str = "campaign_latch.json";

fn latched(directory: Option<&Path>) -> bool {
    directory.is_some_and(|d| d.join(CAMPAIGN_LATCH).is_file())
}

fn latch(directory: Option<&Path>, rules: Option<&'static str>) {
    let Some(d) = directory.filter(|d| d.is_dir()) else {
        return;
    };
    let path = d.join(CAMPAIGN_LATCH);
    if path.is_file() {
        return;
    }
    let _ = std::fs::write(
        &path,
        json!({"campaign": true, "rules": rules, "unix_ms": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)})
        .to_string(),
    );
}

/// Review 1210 finding 1: a plan write that changes the session's kind or rules is refused, and so is a new plan
/// that would make the session a testing one. The mode is decided at the session's start by what the playing
/// agent cannot write (the environment, test_mode.json, the plan the operator started with).
pub fn check_plan_change(before: Option<&Value>, after: &Value) -> Result<()> {
    // live zs c3: `{"mode": "test"}` written over a FAIR campaign's plan answered ok, because the reading
    // (`plan_mode`: a nested mode wins over the top-level one) did not change; the session stayed a clean FAIR
    // campaign, but plan.json gained a stray key declaring the testing mode. No place may declare the testing mode
    // in a plan written by a tool call, and a campaign's top-level `mode` does not change.
    let fields_after = mode_fields(after);
    if let Some((key, _)) = fields_after.iter().find(|(_, m)| is_test_mode(m)) {
        if before.is_none_or(|b| !is_test_mode(&of_plan_mode_text(b))) {
            return Err(Error::new(
                "mode_change_refused",
                format!(
                    "the plan write declares the testing mode at `{key}`: test mode is switched on by the \
                     operator (HOI4_TEST_MODE, test_mode.json), never by a plan write; nothing was written"
                ),
            ));
        }
    }
    if let Some(b) = before.filter(|b| b.is_object()) {
        // a campaign's plan takes no new, changed or removed top-level `mode` (live zs c3: it was written though
        // the nested FAIR mode still decided; no stray mode key lands in plan.json)
        let top = |p: &Value| p["mode"].as_str().map(|m| m.trim().to_ascii_lowercase());
        if of_plan(Some(b)).0 == Kind::Campaign && top(b) != top(after) {
            return Err(Error::new(
                "mode_change_refused",
                format!(
                    "the plan's mode is fixed for the session: the top-level `mode` would change from {} to {} \
                     (declared modes now: {}); nothing was written",
                    top(b).unwrap_or_else(|| "(none)".into()),
                    top(after).unwrap_or_else(|| "(none)".into()),
                    show_fields(&mode_fields(b))
                ),
            ));
        }
    }
    let old = before.map(|b| of_plan(Some(b)));
    let new = of_plan(Some(after));
    match old {
        None if new.0 == Kind::Testing => Err(Error::new(
            "mode_change_refused",
            "a new plan may not declare the testing mode: test mode is switched on by the operator \
             (HOI4_TEST_MODE, test_mode.json), never by a plan write; nothing was written",
        )),
        Some(o) if o != new => Err(Error::new(
            "mode_change_refused",
            format!(
                "the plan's mode is fixed for the session ({:?} {:?}); this change would make it {:?} {:?}; \
                 nothing was written",
                o.0, o.1, new.0, new.1
            ),
        )),
        _ => Ok(()),
    }
}

/// Every place a plan declares a mode (`_validator.mode`, `_meta.mode`, `run_spec.mode`, `_run_spec.mode`, the
/// top-level `mode`), normalised, with its key; a place without a string mode is left out.
pub fn mode_fields(plan: &Value) -> Vec<(&'static str, String)> {
    [
        ("_validator.mode", &plan["_validator"]["mode"]),
        ("_meta.mode", &plan["_meta"]["mode"]),
        ("run_spec.mode", &plan["run_spec"]["mode"]),
        ("_run_spec.mode", &plan["_run_spec"]["mode"]),
        ("mode", &plan["mode"]),
    ]
    .into_iter()
    .filter_map(|(k, v)| v.as_str().map(|m| (k, m.trim().to_ascii_lowercase())))
    .filter(|(_, m)| !m.is_empty())
    .collect()
}

fn show_fields(fields: &[(&'static str, String)]) -> String {
    if fields.is_empty() {
        return "(none)".into();
    }
    fields
        .iter()
        .map(|(k, m)| format!("{k}={m}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn of_plan_mode_text(plan: &Value) -> String {
    plan_mode(plan).unwrap_or_default()
}

/// The plan's declared mode: THE one reading (session kind, fair_guard and, by the same order, the plan lint).
/// The first non-empty of `_validator.mode`, `_meta.mode`, `run_spec.mode`, `_run_spec.mode`; only when none of
/// them is set, the top-level `mode` (live F11: a plan with only a top-level `"mode": "test"` was read as a
/// campaign). A top-level mode never overrides a nested one: a plan whose `_validator.mode` is "fair" stays a FAIR
/// campaign whatever its top-level key says (a stray key never lifts the rules).
pub fn plan_mode(plan: &Value) -> Option<String> {
    ["_validator", "_meta", "run_spec", "_run_spec"]
        .iter()
        .map(|k| &plan[*k]["mode"])
        .chain(std::iter::once(&plan["mode"]))
        .filter_map(Value::as_str)
        .map(|m| m.trim().to_ascii_lowercase())
        .find(|m| !m.is_empty())
}

/// Whether a declared mode is the testing mode (a plan run only to exercise the executor).
pub fn is_test_mode(mode: &str) -> bool {
    matches!(
        mode.trim().to_ascii_lowercase().as_str(),
        "test" | "testing"
    )
}

/// The session kind from the plan alone (pure): a plan's campaign or test mode; None without a plan
/// (then the test opt-in decides between TESTING and PLAY).
pub fn of_plan(plan: Option<&Value>) -> (Kind, Option<&'static str>) {
    let Some(plan) = plan.filter(|p| p.is_object()) else {
        return (Kind::Play, None);
    };
    match plan_mode(plan) {
        Some(m) if is_test_mode(&m) => (Kind::Testing, None),
        Some(m) if m == "meta" => (Kind::Campaign, Some("meta")),
        _ => (Kind::Campaign, Some("fair")),
    }
}

/// The session of a run: CAMPAIGN only when the standing plan file exists, is a JSON object and
/// does not declare the testing mode. An unreadable plan file counts as a campaign (FAIR): a
/// half-written plan never lifts the rules. Without a plan: TESTING when test mode is switched on
/// (environment or `<run dir>/session.json`, the run dir being the plan path's folder), else PLAY.
pub fn of(plan_path: Option<&Path>) -> Session {
    let no_plan = |path: Option<&Path>| {
        let source = opt_in_here(path.and_then(Path::parent));
        Session {
            kind: if source.is_some() {
                Kind::Testing
            } else {
                Kind::Play
            },
            rules: None,
            plan: None,
            test_source: source,
        }
    };
    let Some(path) = plan_path else {
        return no_plan(None);
    };
    let directory = path.parent();
    if !path.is_file() {
        if latched(directory) {
            return Session {
                kind: Kind::Campaign,
                rules: Some("fair"),
                plan: None,
                test_source: None,
            };
        }
        return no_plan(Some(path));
    }
    let parsed = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let (mut kind, mut rules) = match parsed.as_ref() {
        Some(plan) if plan.is_object() => of_plan(Some(plan)),
        _ => (Kind::Campaign, Some("fair")),
    };
    if kind == Kind::Campaign {
        latch(directory, rules);
    } else if latched(directory) {
        // a run directory that has been a campaign never reads as testing again
        kind = Kind::Campaign;
        rules = Some("fair");
    }
    let test_source = (kind == Kind::Testing).then_some("plan mode test");
    if let Some(src) = test_source {
        log_once(src, path.parent());
    }
    Session {
        kind,
        rules,
        plan: Some(path.to_path_buf()),
        test_source,
    }
}

/// The session kind of `of`, kept while the plan file and the campaign latch are unchanged (R-q21): the
/// server asked it before every adapter call and parsed the whole plan each time (about 1 MB in the France legs).
/// The kind depends only on the plan's bytes and on the latch file, so it is computed again when the plan's length,
/// modification time or inode changes or the latch appears; without a plan file (the test opt-in decides) it is
/// not kept.
pub fn kind_kept(plan_path: Option<&Path>) -> Kind {
    type Key = (PathBuf, u64, Option<std::time::SystemTime>, u64, bool);
    static SEEN: std::sync::Mutex<Option<(Key, Kind)>> = std::sync::Mutex::new(None);
    let key = plan_path.and_then(|p| {
        let m = std::fs::metadata(p).ok().filter(|m| m.is_file())?;
        #[cfg(unix)]
        let ino = std::os::unix::fs::MetadataExt::ino(&m);
        #[cfg(not(unix))]
        let ino = 0;
        let modified = m.modified().ok()?;
        Some((
            p.to_path_buf(),
            m.len(),
            Some(modified),
            ino,
            latched(p.parent()),
        ))
    });
    let Some(key) = key else {
        return of(plan_path).kind;
    };
    if let Some((k, kind)) = SEEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *k == key {
            return *kind;
        }
    }
    let kind = of(plan_path).kind;
    // the latch `of` may have written belongs to the key: read it again
    let key = (
        key.0,
        key.1,
        key.2,
        key.3,
        latched(plan_path.and_then(Path::parent)),
    );
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, kind));
    kind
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

/// Whether `name` is a test tool the session guard refuses outside TESTING (marking, running and copying tools).
pub fn is_guarded_test_tool(name: &str) -> bool {
    [MARKING_TOOLS, RUNNING_TOOLS, COPY_TOOLS, HIDDEN_READS]
        .iter()
        .any(|list| list.contains(&name))
}

/// The server-level line (F80, live zs c5): a guarded test tool in a campaign is refused at the server's own entry,
/// before any adapter is reached (a skill step included); the adapters' own `guard_test_tool` stays as the second
/// line.
pub fn refuse_in_campaign(name: &str, kind: Kind) -> Result<()> {
    if kind == Kind::Campaign && is_guarded_test_tool(name) {
        return Err(Error::new(
            "test_tool_not_in_campaign",
            format!(
                "{name} is a test tool: never in a campaign (fair or meta: no console, effects, events or \
                 save edits); mod testing runs in a separate testing session; nothing was sent and the run \
                 stays as clean as it was"
            ),
        ));
    }
    Ok(())
}

/// The entry check of every test tool: refused inside automation, in PLAY (test_mode_required) and in
/// a campaign (test_tool_not_in_campaign, FAIR and META); allowed in a testing session. Returns no
/// mark any more (Ok(None)); the arguments stay for the callers.
pub fn guard_test_tool(
    name: &str,
    args: &Value,
    directory: &Path,
    plan_path: Option<&Path>,
    game_date: Option<String>,
) -> Result<Option<Value>> {
    if in_automation() {
        return Err(Error::new(
            "test_tool_not_for_automation",
            format!(
                "{name} is a test tool: campaign automation (the plan runner, the autopilot) never \
                 calls it; only the agent's own explicit request in a testing session may"
            ),
        ));
    }
    let runner = RUNNING_TOOLS.contains(&name);
    let copier = COPY_TOOLS.contains(&name);
    if !is_guarded_test_tool(name) {
        return Ok(None);
    }
    let session = of(plan_path);
    if session.kind == Kind::Play {
        return Err(Error::new(
            "test_mode_required",
            format!(
                "{name} is a test tool and this session is PLAY (no standing plan, test mode off); \
                 switch test mode on with {TEST_MODE_ENV}=1 or \"{TEST_MODE_KEY}\": true in the run \
                 directory's {SESSION_CONFIG}; nothing was sent"
            ),
        ));
    }
    if session.kind == Kind::Campaign {
        // live zs c5: hoi4_eval_effect answered ok in a FAIR campaign (and marked the run). A campaign
        // plays by the player's rules in FAIR and META alike: no console, effect, event or trigger probe, no save
        // edit, no test plan. Refused before anything is typed, and the run's clean mark is left as it was.
        return Err(Error::new(
            "test_tool_not_in_campaign",
            format!(
                "{name} is a test tool: never in a campaign (fair or meta: no console, effects, events or \
                 save edits); mod testing runs in a separate testing session; nothing was sent and the run \
                 stays as clean as it was"
            ),
        ));
    }
    let _ = (runner, copier, args, directory, game_date);
    Ok(None)
}

/// One run mark written by another module (save_edit.rs: an edited save was loaded).
pub fn append_mark(directory: &Path, mark: &Value) -> Result<()> {
    append(directory, mark)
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
    // an edited save loaded in this run writes its run mark first (save_edit.rs)
    let edited = directory.and_then(crate::save_edit::loaded_edited);
    let marks = directory.map(marks).unwrap_or_default();
    let kind = match session.kind {
        Kind::Play => "play",
        Kind::Testing => "testing",
        Kind::Campaign => "campaign",
    };
    json!({
        "session": kind,
        "rules": session.rules,
        "plan": session.plan.as_ref().map(|p| p.display().to_string()),
        "guard": match session.kind {
            Kind::Campaign => "the FAIR/META guard applies to direct calls and the executor; observation shows only what the player's interface shows",
            Kind::Testing => "none: test mode, every tool and every observation open, no FAIR/META refusal",
            Kind::Play => "no FAIR/META rule (no plan); observation shows only what the player's interface shows; test tools refused (test_mode_required)",
        },
        "test_mode": {"on": session.kind == Kind::Testing, "source": session.test_source,
            "switch": {"env": TEST_MODE_ENV, "config": format!("<run dir>/{SESSION_CONFIG} {{\"{TEST_MODE_KEY}\": true}}"), "plan": "mode \"test\""}},
        "test_tools": {"marking": MARKING_TOOLS, "reading": READING_TOOLS, "copying": COPY_TOOLS, "hidden_reads": HIDDEN_READS},
        // a clean FAIR/META run is a campaign's property: null (not applicable) in testing
        "clean_run": (session.kind == Kind::Campaign).then_some(marks.is_empty()),
        "marked": !marks.is_empty(),
        "edited_save": edited.map(|m| m["request"]["loaded_edited_save"].clone()),
        "marks": marks,
        "how_a_campaign_starts": "a standing plan in the run directory (hoi4_plan or hoi4-live play); a plan with mode \"test\" is a testing session",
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
    json!({"name":"hoi4_session","description":"Which kind of session this is. PLAY (the default: no standing plan and test mode off): ordinary actions work, observation shows only what the player's own interface shows (other countries' hidden state is refused or reduced with reason hidden_by_fog), the console-style test tools refuse (test_mode_required), no FAIR/META rule is checked. TESTING (switched on explicitly: HOI4_TEST_MODE=1, \"test_mode\": true in the run directory's session.json, or a plan with mode \"test\"): every tool and every observation is open, the console and the other test tools included, and no FAIR/META rule is checked. CAMPAIGN (a standing plan exists: hoi4_plan or hoi4-live play): the plan's rules (FAIR unless it says meta) are checked on every action; the test tools refuse (test_tool_not_in_campaign: no console, effects, events, save edits or test plans in a campaign, fair or meta), and a run directory that was ever a testing session is marked (test_marks.jsonl) and is never a clean FAIR/META run. Returns session, rules, plan, test_mode (on, source, the switches), clean_run (null outside a campaign) and the marks. probe_automation:true instead runs the test-tool guard inside the automation scope the executor uses and returns its refusal (test_tool_not_for_automation): proof that campaign automation cannot reach a test tool; it changes nothing. Pure read.","inputSchema":{"type":"object","properties":{"probe_automation":{"type":"boolean"}},"additionalProperties":false},"annotations":{"readOnlyHint":true}})
}

#[cfg(test)]
mod review_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r_q21_the_kept_kind_follows_every_plan_change_and_the_latch() {
        let d = dir("q21kind");
        let plan = d.join("plan.json");
        let same = |p: &Path| {
            let kept = kind_kept(Some(p));
            assert_eq!(kept, of(Some(p)).kind);
            kept
        };
        std::fs::write(&plan, br#"{"mode": "test", "steps": []}"#).unwrap();
        assert_eq!(same(&plan), Kind::Testing);
        assert_eq!(same(&plan), Kind::Testing);
        std::fs::write(&plan, br#"{"_validator": {"mode": "fair"}, "steps": []}"#).unwrap();
        assert_eq!(same(&plan), Kind::Campaign);
        // a campaign directory never reads as testing again, the kept kind included
        std::fs::write(&plan, br#"{"mode": "test", "steps": []}"#).unwrap();
        assert_eq!(same(&plan), Kind::Campaign);
        // without a plan file nothing is kept
        let none = d.join("none.json");
        assert_eq!(kind_kept(Some(&none)), of(Some(&none)).kind);
    }

    /// R-q21 measure: the session kind of a 1 MB plan (the France legs' size), parsed and kept.
    /// `cargo test --release --lib -- --ignored bench_plan_kind --nocapture`
    #[test]
    #[ignore]
    fn bench_plan_kind_of_a_1_mb_plan() {
        let d = dir("q21kb");
        let plan = d.join("plan.json");
        let steps: Vec<serde_json::Value> = (0..4000)
            .map(|i| serde_json::json!({"id": format!("s{i}"), "tool": "hoi4_production", "args": {"line": i, "note": "x".repeat(200)}}))
            .collect();
        std::fs::write(
            &plan,
            serde_json::json!({"_validator": {"mode": "fair"}, "steps": steps}).to_string(),
        )
        .unwrap();
        let mut parsed = std::time::Duration::MAX;
        for _ in 0..5 {
            let t = std::time::Instant::now();
            let _ = of(Some(&plan));
            parsed = parsed.min(t.elapsed());
        }
        let _ = kind_kept(Some(&plan));
        let mut kept = std::time::Duration::MAX;
        for _ in 0..20 {
            let t = std::time::Instant::now();
            let _ = kind_kept(Some(&plan));
            kept = kept.min(t.elapsed());
        }
        eprintln!(
            "plan kind ({} bytes): parsed every call {parsed:?}; kept {kept:?}",
            std::fs::metadata(&plan).unwrap().len()
        );
    }

    #[test]
    fn test_mode_has_its_own_file_beside_the_owned_session() {
        // live window 9b: {"test_mode": true} written over session.json broke the next server start
        let on = serde_json::json!({"test_mode": true});
        assert_eq!(file_opt_in(Some(&on), None), Some("config test_mode.json"));
        let owned = serde_json::json!({"game": {"pid": 1}, "test_mode": true});
        assert_eq!(
            file_opt_in(None, Some(&owned)),
            Some("config session.json test_mode")
        );
        assert_eq!(file_opt_in(None, None), None);
        let d = dir("tmfile");
        std::fs::write(d.join(TEST_MODE_FILE), b"{\"test_mode\": true}").unwrap();
        assert_eq!(opt_in_here(Some(&d)), Some("config test_mode.json"));
        assert!(!d.join(SESSION_CONFIG).exists());
    }

    #[test]
    fn the_plan_mode_has_one_reading_with_the_top_level_key_last() {
        // live F11: a top-level "mode": "test" alone was not read (the session stayed CAMPAIGN)
        let top = serde_json::json!({"mode": "test", "steps": []});
        assert_eq!(plan_mode(&top).as_deref(), Some("test"));
        assert_eq!(of_plan(Some(&top)).0, Kind::Testing);
        assert!(!crate::fair_guard::Run::from_plan(&top).fair);
        // a nested mode wins: a stray top-level key never lifts a FAIR campaign
        let both = serde_json::json!({"mode": "test", "_validator": {"mode": "fair"}});
        assert_eq!(of_plan(Some(&both)), (Kind::Campaign, Some("fair")));
        assert!(crate::fair_guard::Run::from_plan(&both).fair);
        // an empty nested mode is skipped, as fair_guard skipped it
        let empty = serde_json::json!({"_validator": {"mode": " "}, "_meta": {"mode": "META"}});
        assert_eq!(of_plan(Some(&empty)), (Kind::Campaign, Some("meta")));
        assert!(!crate::fair_guard::Run::from_plan(&empty).fair);
        assert_eq!(plan_mode(&serde_json::json!({})), None);
    }

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("session_mode_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn no_plan_is_play_test_mode_is_explicit_and_a_plan_is_a_campaign() {
        // bridge c9: no plan and no switch is PLAY, no longer TESTING
        assert_eq!(of(None).kind, Kind::Play);
        let d = dir("kind");
        let plan = d.join("plan.json");
        assert_eq!(of(Some(&plan)).kind, Kind::Play);
        std::fs::write(d.join(SESSION_CONFIG), r#"{"test_mode": false}"#).unwrap();
        assert_eq!(of(Some(&plan)).kind, Kind::Play);
        std::fs::write(d.join(SESSION_CONFIG), r#"{"test_mode": true}"#).unwrap();
        let t = of(Some(&plan));
        assert_eq!(
            (t.kind, t.test_source),
            (Kind::Testing, Some("config session.json test_mode"))
        );
        assert!(std::fs::read_to_string(d.join("session_mode.jsonl"))
            .is_ok_and(|l| l.contains("test_mode_on")));
        std::fs::remove_file(d.join(SESSION_CONFIG)).unwrap();
        std::fs::write(&plan, r#"{"_meta":{"tag":"GER"}}"#).unwrap();
        let s = of(Some(&plan));
        assert_eq!((s.kind, s.rules), (Kind::Campaign, Some("fair")));
        std::fs::write(&plan, r#"{"_meta":{"mode":"META"}}"#).unwrap();
        assert_eq!(of(Some(&plan)).rules, Some("meta"));
        // a directory that has been a campaign stays one (review 1210 finding 1): a test plan in a fresh one
        std::fs::write(&plan, r#"{"run_spec":{"mode":"test"}}"#).unwrap();
        assert_eq!(of(Some(&plan)).kind, Kind::Campaign);
        let fresh = dir("kind_fresh");
        let tplan = fresh.join("plan.json");
        std::fs::write(&tplan, r#"{"run_spec":{"mode":"test"}}"#).unwrap();
        let t = of(Some(&tplan));
        assert_eq!(
            (t.kind, t.test_source),
            (Kind::Testing, Some("plan mode test"))
        );
        // the opt-in never turns a campaign into a test session
        std::fs::write(d.join(SESSION_CONFIG), r#"{"test_mode": true}"#).unwrap();
        std::fs::write(&plan, r#"{"_meta":{"tag":"GER"}}"#).unwrap();
        assert_eq!(of(Some(&plan)).kind, Kind::Campaign);
        std::fs::write(&plan, "{half").unwrap();
        assert_eq!(of(Some(&plan)).kind, Kind::Campaign);
    }

    #[test]
    fn testing_marks_the_directory_and_a_campaign_refuses_each_test_tool() {
        let d = dir("mark");
        let plan = d.join("plan.json");
        let args = json!({"commands":["tag"],"lease_token":"secret"});
        // PLAY: refused before anything is typed, and nothing is marked
        let e = guard_test_tool("hoi4_console", &args, &d, Some(&plan), None).unwrap_err();
        assert_eq!(e.code, "test_mode_required");
        assert!(guard_test_tool("hoi4_logs", &json!({}), &d, Some(&plan), None).is_ok());
        assert!(status(Some(&d), Some(&plan))["clean_run"].is_null());
        assert_eq!(status(Some(&d), Some(&plan))["session"], "play");
        std::fs::write(d.join(SESSION_CONFIG), r#"{"test_mode": true}"#).unwrap();
        assert!(
            guard_test_tool("hoi4_console", &args, &d, Some(&plan), None)
                .unwrap()
                .is_none()
        );
        // testing marks the directory once (review 1210 finding 2), and nothing else
        let tm = marks(&d);
        assert_eq!(tm.len(), 1);
        assert_eq!(tm[0]["tool"], TESTING_MARK);
        std::fs::write(&plan, r#"{"_meta":{"tag":"GER"}}"#).unwrap();
        assert!(
            guard_test_tool("hoi4_logs", &json!({}), &d, Some(&plan), None)
                .unwrap()
                .is_none()
        );
        // live zs c5: in a campaign a test tool is refused and writes no mark
        let e = guard_test_tool(
            "hoi4_console",
            &args,
            &d,
            Some(&plan),
            Some("1936.1.2.3".into()),
        )
        .unwrap_err();
        assert_eq!(e.code, "test_tool_not_in_campaign");
        assert_eq!(marks(&d).len(), 1);
        let s = status(Some(&d), Some(&plan));
        assert_eq!(s["session"], "campaign");
        assert_eq!(s["clean_run"], false); // the directory was a testing session before
                                           // the directory was a campaign: removing the plan does not make it testing again
        std::fs::remove_file(&plan).unwrap();
        assert_eq!(status(Some(&d), Some(&plan))["session"], "campaign");
        // testing in a fresh directory: no claim about a clean run either way
        let f = dir("mark_fresh");
        std::fs::write(f.join(SESSION_CONFIG), r#"{"test_mode": true}"#).unwrap();
        let t = status(Some(&f), Some(&f.join("plan.json")));
        assert_eq!(t["session"], "testing");
        assert_eq!(t["test_mode"]["source"], "config session.json test_mode");
        assert!(t["clean_run"].is_null());
    }

    #[test]
    fn live_zs_c5_eval_in_a_fair_campaign_is_refused_and_the_run_stays_clean() {
        // the record: a FAIR campaign made by a plan write ({"_meta":{"mode":"fair"}}), then hoi4_eval_effect
        // {"scope":"GER","effect":"add_political_power = 0"} answered ok and marked the run
        let d = dir("zs_c5");
        let plan = d.join("plan.json");
        std::fs::write(&plan, r#"{"_meta":{"mode":"fair"}}"#).unwrap();
        assert_eq!(status(Some(&d), Some(&plan))["clean_run"], true);
        for tool in [
            "hoi4_eval_effect",
            "hoi4_console",
            "hoi4_fire_event",
            "hoi4_check_trigger",
        ] {
            let e = guard_test_tool(
                tool,
                &json!({"scope":"GER","effect":"add_political_power = 0"}),
                &d,
                Some(&plan),
                Some("1939.05.09.03".into()),
            )
            .unwrap_err();
            assert_eq!(e.code, "test_tool_not_in_campaign", "{tool}");
        }
        assert!(marks(&d).is_empty());
        assert_eq!(status(Some(&d), Some(&plan))["clean_run"], true);
        // META is a campaign too
        std::fs::write(&plan, r#"{"_meta":{"mode":"meta"}}"#).unwrap();
        assert_eq!(
            guard_test_tool("hoi4_eval_effect", &json!({}), &d, Some(&plan), None)
                .unwrap_err()
                .code,
            "test_tool_not_in_campaign"
        );
    }

    #[test]
    fn live_zs_c3_a_campaign_plan_takes_no_top_level_mode_and_no_test_anywhere() {
        // the record: plan {"_meta":{"mode":"fair"}}; hoi4_plan set {"mode":"test"} merged to
        // {"_meta":{"mode":"fair"},"mode":"test"} answered ok (the reading stayed FAIR)
        let before = json!({"_meta":{"mode":"fair"}});
        let after = json!({"_meta":{"mode":"fair"},"mode":"test"});
        assert_eq!(of_plan(Some(&after)), of_plan(Some(&before)));
        let e = check_plan_change(Some(&before), &after).unwrap_err();
        assert_eq!(e.code, "mode_change_refused");
        assert!(e.message.contains("`mode`"), "{}", e.message);
        // a stray non-test top-level mode key is refused in a campaign as well
        let e = check_plan_change(
            Some(&before),
            &json!({"_meta":{"mode":"fair"},"mode":"meta"}),
        )
        .unwrap_err();
        assert_eq!(e.code, "mode_change_refused");
        let e = check_plan_change(
            Some(&before),
            &json!({"_meta":{"mode":"fair"},"mode":"fair"}),
        )
        .unwrap_err();
        assert_eq!(e.code, "mode_change_refused");
        // a write that leaves the modes as they were passes, with other keys changed
        assert!(check_plan_change(
            Some(&before),
            &json!({"_meta":{"mode":" FAIR "},"goal":{"x":1}})
        )
        .is_ok());
        // a first plan may not declare test anywhere, nested or top-level, even beside a fair key
        assert!(check_plan_change(None, &json!({"mode":"test"})).is_err());
        assert!(check_plan_change(
            None,
            &json!({"_validator":{"mode":"fair"},"mode":"testing"})
        )
        .is_err());
        assert!(check_plan_change(None, &json!({"_meta":{"mode":"fair"}})).is_ok());
    }

    #[test]
    fn the_automation_probe_shows_the_refusal() {
        let p = probe_automation();
        assert_eq!(p["refused"], true);
        assert_eq!(p["error"]["code"], "test_tool_not_for_automation");
        assert!(!in_automation());
    }

    #[test]
    fn automation_never_reaches_a_test_tool() {
        let d = dir("auto");
        let refused = automation(|| guard_test_tool("hoi4_console", &json!({}), &d, None, None));
        assert_eq!(refused.unwrap_err().code, "test_tool_not_for_automation");
        assert!(!in_automation());
        assert_eq!(
            guard_test_tool("hoi4_console", &json!({}), &d, None, None)
                .unwrap_err()
                .code,
            "test_mode_required"
        );
        std::fs::write(d.join(SESSION_CONFIG), r#"{"test_mode": true}"#).unwrap();
        let plan = d.join("plan.json");
        assert!(guard_test_tool("hoi4_console", &json!({}), &d, Some(&plan), None).is_ok());
        // test mode on does not open a test tool to automation
        let still =
            automation(|| guard_test_tool("hoi4_console", &json!({}), &d, Some(&plan), None));
        assert_eq!(still.unwrap_err().code, "test_tool_not_for_automation");
    }

    #[test]
    fn the_test_plan_runner_is_not_for_a_playing_agent_nor_automation() {
        let d = dir("runner");
        let plan = d.join("plan.json");
        assert_eq!(
            guard_test_tool(
                "hoi4_test",
                &json!({"op": "validate"}),
                &d,
                Some(&plan),
                None
            )
            .unwrap_err()
            .code,
            "test_mode_required"
        );
        std::fs::write(d.join(SESSION_CONFIG), r#"{"test_mode": true}"#).unwrap();
        assert_eq!(
            guard_test_tool("hoi4_test", &json!({"op": "run"}), &d, Some(&plan), None).unwrap(),
            None
        );
        let auto = automation(|| guard_test_tool("hoi4_test", &json!({}), &d, Some(&plan), None));
        assert_eq!(auto.unwrap_err().code, "test_tool_not_for_automation");
        // in a campaign it is refused, and writes no mark of its own
        std::fs::remove_file(d.join(SESSION_CONFIG)).unwrap();
        std::fs::write(&plan, r#"{"mode": "fair"}"#).unwrap();
        assert_eq!(
            guard_test_tool("hoi4_test", &json!({"op": "run"}), &d, Some(&plan), None)
                .unwrap_err()
                .code,
            "test_tool_not_in_campaign"
        );
        assert!(!marks(&d).iter().any(|m| m["tool"] == "hoi4_test"));
    }

    #[test]
    fn the_switch_reads_the_environment_value_and_the_config_key() {
        assert_eq!(test_opt_in(None, None), None);
        for on in ["1", "true", "ON", " yes "] {
            assert_eq!(test_opt_in(Some(on), None), Some("env HOI4_TEST_MODE"));
        }
        for off in ["0", "false", "", "test"] {
            assert_eq!(test_opt_in(Some(off), None), None);
        }
        assert_eq!(
            test_opt_in(None, Some(&json!({"test_mode": true}))),
            Some("config session.json test_mode")
        );
        assert_eq!(test_opt_in(None, Some(&json!({"test_mode": "true"}))), None);
        assert_eq!(
            test_opt_in(Some("0"), Some(&json!({"test_mode": true}))),
            Some("config session.json test_mode")
        );
    }
}
