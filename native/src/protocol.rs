use crate::{
    army, calendar, construction, economy,
    error::{Error, Result},
    game, gui, own_focus,
    platform::Process,
    production_lines, research, research_folders, research_ui, technology,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The state recorder's reads (key, tool, arguments): the same list as
/// hoi4_live/observe/reads.py READS, taken by `hoi4_state_snapshot` in one call.
const STATE_READS: [(&str, &str, &str); 32] = [
    ("session", "hoi4_session", "{}"),
    ("overview", "hoi4_overview", "{}"),
    ("country_status", "hoi4_country_status", "{}"),
    ("economy", "hoi4_economy", "{}"),
    ("economy_detail", "hoi4_economy_detail", "{}"),
    ("resources", "hoi4_resources", "{}"),
    (
        "production_lines",
        "hoi4_production_lines",
        r#"{"limit":128}"#,
    ),
    ("production_shortages", "hoi4_production_shortages", "{}"),
    ("stockpile", "hoi4_stockpile", "{}"),
    (
        "construction_queue",
        "hoi4_construction_queue",
        r#"{"limit":128,"include_location":true}"#,
    ),
    ("research_extras", "hoi4_research_extras", "{}"),
    ("doctrines", "hoi4_doctrines", "{}"),
    ("commanders", "hoi4_commanders", "{}"),
    ("armies", "hoi4_armies", r#"{"threat":false}"#),
    ("supply", "hoi4_supply", r#"{"summary":false}"#),
    ("wars", "hoi4_wars", "{}"),
    ("war_stats", "hoi4_war_stats", "{}"),
    ("battles", "hoi4_battles", r#"{"limit":40}"#),
    ("diplomacy", "hoi4_diplomacy_state", "{}"),
    ("air", "hoi4_air", "{}"),
    ("air_regions", "hoi4_air_regions", "{}"),
    ("fleets", "hoi4_fleets", "{}"),
    ("convoys", "hoi4_convoys", "{}"),
    ("occupation", "hoi4_occupation", "{}"),
    ("intelligence", "hoi4_intelligence", "{}"),
    ("mios", "hoi4_mios", "{}"),
    ("special_projects", "hoi4_special_projects", "{}"),
    ("templates", "hoi4_division_templates", "{}"),
    ("alerts", "hoi4_alerts", "{}"),
    ("events", "hoi4_events", "{}"),
    ("focus_completed", "hoi4_focus_completed", r#"{"limit":1}"#),
    ("observe", "hoi4_observe", r#"{"since":0,"limit":200}"#),
];
mod assignment_wait;
#[cfg(test)]
mod skill_route_tests;
mod verified_reads;
pub mod worker_events;
mod worker_wait;
pub struct Server {
    pub process: Option<Box<dyn Process + Send + Sync>>,
    pub unavailable: Option<Error>,
}
/// Only an owned supervisor supplies a verified ordinary-input implementation.
/// Standalone readers and unavailable platform adapters expose observations.
pub trait Commands: Send + Sync {
    fn tools(&self) -> Vec<Value>;
    fn supports(&self, name: &str) -> bool;
    fn call(&self, process: &dyn Process, name: &str, args: &Value) -> Result<Value>;
    fn capabilities(&self) -> Value;
    /// Where the standing plan lives (`hoi4_plan`, `hoi4_plan_run`), if this
    /// adapter has a run directory.
    fn plan_path(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// State of the server-side `stop_on_date` watcher, when this adapter has one.
    fn date_stop_status(&self) -> Option<Value> {
        None
    }
    /// Read-only lifecycle notification scoped to this exact owned controller.
    /// Default readers have no worker and retain ordinary bounded polling.
    fn wait_events(&self) -> Option<std::sync::Arc<worker_events::Events>> {
        None
    }
    /// The game content the FAIR guards judge templates, submarines and mines by
    /// (`crate::fair_guard::Facts`); None skips those guards.
    fn fair_facts(
        &self,
        _process: &dyn Process,
    ) -> Option<std::sync::Arc<crate::fair_guard::Facts>> {
        None
    }
    /// The running game's install folder and its enabled mods (descriptor name, folder), for
    /// hoi4_test; None when this adapter cannot tell.
    fn test_content(
        &self,
        _process: &dyn Process,
    ) -> Option<(std::path::PathBuf, Vec<(String, std::path::PathBuf)>)> {
        None
    }
    /// `hoi4_skill_run` with its steps sent through `call` (the server's own entry, review 1210 finding 6: each
    /// step passes the visibility rule, the FAIR guard and the edited-save refusal); None when this adapter has
    /// no skills.
    fn skill_run(
        &self,
        _process: &dyn Process,
        _args: &Value,
        _call: &dyn Fn(&str, &Value) -> Result<Value>,
    ) -> Option<Result<Value>> {
        None
    }
    /// Whether the module lane takes this order now (it runs beside the input controller, never waiting for an
    /// input order's UI run); false where there is no such lane.
    fn order_lane_takes(&self, _name: &str, _args: &Value) -> bool {
        false
    }
}

/// The server's own tools as the plan runner's tool set.
struct Internal<'a> {
    server: &'a Server,
    commands: &'a dyn Commands,
}
impl crate::plan_run::Tools for Internal<'_> {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        // Internal read for the runner (never a listed tool): the date watcher's state.
        if name == "hoi4_date_stop" {
            return self.commands.date_stop_status().ok_or_else(|| {
                Error::new("capability_unavailable", "No server-side date watcher")
            });
        }
        // every input-route call takes the process's one input lane (exec_loop::with_input)
        if crate::exec_loop::is_input_call(name, args) {
            // the old tick's own orders take the lane as they are; any other caller's (the core's
            // input worker) is counted waiting, so the tick yields to it, and its wait measured
            if crate::tick_cadence::in_cadence() {
                return crate::exec_loop::with_input(|| {
                    crate::session_mode::automation(|| {
                        self.server.call(name, args, Some(self.commands))
                    })
                });
            }
            return crate::tick_cadence::other_input(|got| {
                crate::exec_loop::with_input(|| {
                    got();
                    crate::session_mode::automation(|| {
                        self.server.call(name, args, Some(self.commands))
                    })
                })
            });
        }
        crate::session_mode::automation(|| self.server.call(name, args, Some(self.commands)))
    }
}

/// THE HOSTED CORE (CONTRACT "the core owns the loop"): the server runs the executor core on its
/// own thread from the run's start to its stop, whether or not a plan-run call is in flight (a
/// player takes seconds to minutes between calls; a live 1939 declaration bed: no core row for 80 s, then 1,575
/// hours missed). A plan-run call only attaches its plan and lease. The core's input-route
/// orders run on one input worker under the input lane.
pub fn core_host(server: &Server, commands: &dyn Commands, stop: &std::sync::atomic::AtomicBool) {
    use std::sync::atomic::Ordering;
    let tools = Internal { server, commands };
    crate::exec_loop::CORE_HOSTED.store(true, Ordering::Relaxed);
    // until a plan-run call attaches a plan with executor.core on
    let key = loop {
        if stop.load(Ordering::Relaxed) {
            crate::exec_loop::CORE_HOSTED.store(false, Ordering::Relaxed);
            return;
        }
        if let Some((p, _)) = crate::exec_loop::ATTACH
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            break p;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    crate::plan_run::cores()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(key.clone())
        .or_insert_with(|| crate::plan_run::new_core(&key));
    let cached: std::sync::Mutex<(Option<std::time::SystemTime>, Option<Value>)> =
        std::sync::Mutex::new((None, None));
    let plan = || -> Option<Value> {
        let m = std::fs::metadata(&key).and_then(|m| m.modified()).ok();
        let mut c = cached.lock().unwrap_or_else(|e| e.into_inner());
        if c.1.is_none() || c.0 != m {
            *c = (
                m,
                std::fs::read_to_string(&key)
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok()),
            );
        }
        c.1.clone().filter(|p| p["executor"]["core"] == json!(true))
    };
    let lease = || {
        crate::exec_loop::ATTACH
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|a| a.1.clone())
    };
    #[cfg(target_os = "macos")]
    let ring = crate::launch::macos::hour_ring::RingSignal::start(5).ok();
    #[cfg(not(target_os = "macos"))]
    let ring: Option<crate::exec_loop::PollSignal> = None;
    let poll = crate::exec_loop::PollSignal {
        every: Duration::from_millis(50),
    };
    let signal: &dyn crate::exec_loop::HourSignal = match &ring {
        Some(r) => r,
        None => &poll,
    };
    // the old tick's daily cadence beside the core, stopping with it (tick_cadence)
    let core_done = std::sync::atomic::AtomicBool::new(false);
    let hours = std::thread::scope(|s| {
        s.spawn(|| daily_ticks(&tools, &key, stop, &core_done));
        let hours = crate::exec_loop::run_core(
            crate::plan_run::cores(),
            &key,
            &tools,
            &plan,
            &lease,
            signal,
            stop,
            true,
        );
        core_done.store(true, Ordering::Relaxed);
        hours
    });
    eprintln!("[core] {}", json!({"hosted": true, "hours": hours}));
    crate::exec_loop::CORE_HOSTED.store(false, Ordering::Relaxed);
}
/// The old tick's one driver beside the hosted core (tick_cadence), on wherever the core is
/// hosted and stopping with it: `hoi4_plan_run` with the attached lease, run again at once while
/// it acts, else on the next game hour; aside for a plan-run call in flight (the autopilot's step
/// stands aside while this runs). Rows to stderr (`[cadence]`), counters and the waiting work to
/// the core memory (`tick:cadence`, `tick:waiting`).
fn daily_ticks(
    tools: &Internal,
    key: &std::path::Path,
    stop: &std::sync::atomic::AtomicBool,
    core_done: &std::sync::atomic::AtomicBool,
) {
    use crate::plan_run::Tools as _;
    use std::sync::atomic::Ordering;
    let halt = std::sync::atomic::AtomicBool::new(false);
    let clock = || {
        if stop.load(Ordering::Relaxed) || core_done.load(Ordering::Relaxed) {
            halt.store(true, Ordering::Relaxed);
        }
        tools
            .call("hoi4_time", &json!({}))
            .ok()
            .and_then(|t| t["date"]["raw"].as_i64())
    };
    let tick = || -> std::result::Result<crate::tick_cadence::TickResult, String> {
        let lease = crate::exec_loop::ATTACH
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|a| a.1.clone())
            .ok_or("no lease attached")?;
        let body = tools
            .call(
                "hoi4_plan_run",
                &json!({"seconds": crate::plan_run::run_yield_secs(), "lease_token": lease}),
            )
            .map_err(|e| format!("{}: {}", e.code, e.message))?;
        let acted = body["actions"].as_array().is_some_and(|a| !a.is_empty());
        let hour = tools
            .call("hoi4_time", &json!({}))
            .ok()
            .and_then(|t| t["date"]["raw"].as_i64())
            .unwrap_or(0);
        let (carried, due_cut, starved, turns, waits) = PLAN_STATE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .map(|s| {
                let (c, d) = crate::plan_run::tick_carry(s);
                (
                    c.map(str::to_string),
                    d,
                    crate::plan_run::lanes_without_turn(s, hour),
                    crate::plan_run::lane_turns_today(s, hour),
                    crate::plan_run::lane_waits(s, hour),
                )
            })
            .unwrap_or_default();
        let turn = body["turn"].clone();
        Ok(crate::tick_cadence::TickResult {
            acted,
            carried,
            due_cut,
            starved,
            turns,
            waits,
            turn,
        })
    };
    let record = |rows: Vec<Value>, counters: Value, fact: Option<Value>| {
        for r in &rows {
            eprintln!("[cadence] {r}");
        }
        let mut map = crate::plan_run::cores()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(c) = map.get_mut(key) {
            c.mem
                .insert(crate::tick_cadence::CADENCE_ROW.into(), counters);
            if let Some(f) = fact {
                c.mem.insert(crate::tick_cadence::WAITING_ROW.into(), f);
            }
        }
    };
    let c = crate::tick_cadence::host(
        &halt,
        Duration::from_millis(100),
        &clock,
        &crate::plan_run::run_in_flight,
        &tick,
        &record,
    );
    eprintln!(
        "[cadence] {}",
        json!({"kind": "end", "by": "tick_cadence", "counters": c.counters()})
    );
}

/// The server's read tools for a rule that only reads (with or without a command adapter).
struct Reads<'a> {
    server: &'a Server,
    commands: Option<&'a dyn Commands>,
}
impl crate::plan_run::Tools for Reads<'_> {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        crate::session_mode::automation(|| self.server.call(name, args, self.commands))
    }
}
/// The content folder holding the running game's focus files and the DLCs it has.
pub(crate) fn focus_content(
    exe: &str,
) -> Result<(std::path::PathBuf, crate::focus_rules::live::Dlcs)> {
    use crate::focus_rules::live::Dlcs;
    let found = crate::launch::macos::game_content(exe)?;
    let dlcs = Dlcs::read(&found.install, found.disabled_dlcs.as_deref());
    Ok((found.content, dlcs))
}
/// Whether this call runs in a testing session (session_mode.rs), the plan file's verdict cached
/// by its path, length and modification time (the plan runner calls the server many times a
/// tick; the plan is parsed again only when it changed).
/// The session kind for the visibility rule, read at most once a second (the plan file and the
/// test-mode switch; session_mode.rs).
fn session_kind(commands: Option<&dyn Commands>) -> crate::session_mode::Kind {
    type Seen = (
        Option<std::path::PathBuf>,
        Instant,
        crate::session_mode::Kind,
    );
    static SEEN: std::sync::Mutex<Option<Seen>> = std::sync::Mutex::new(None);
    let path = commands.and_then(|c| c.plan_path());
    let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((p, at, kind)) = seen.as_ref() {
        if *p == path && at.elapsed() < Duration::from_secs(1) {
            return *kind;
        }
    }
    let kind = crate::session_mode::kind_kept(path.as_deref());
    *seen = Some((path, Instant::now(), kind));
    kind
}

/// The session kind as the overview names it.
fn session_label(kind: crate::session_mode::Kind) -> &'static str {
    match kind {
        crate::session_mode::Kind::Play => "play",
        crate::session_mode::Kind::Testing => "testing",
        crate::session_mode::Kind::Campaign => "campaign",
    }
}

fn testing_session(commands: Option<&dyn Commands>) -> bool {
    type Seen = (std::path::PathBuf, u64, Option<std::time::SystemTime>, bool);
    static SEEN: std::sync::Mutex<Option<Seen>> = std::sync::Mutex::new(None);
    let Some(path) = commands.and_then(|c| c.plan_path()) else {
        return true;
    };
    let Ok(meta) = std::fs::metadata(&path) else {
        return true;
    };
    let (len, modified) = (meta.len(), meta.modified().ok());
    let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((p, l, m, testing)) = seen.as_ref() {
        if *p == path && *l == len && *m == modified && modified.is_some() {
            return *testing;
        }
    }
    // the loaded game's calendar applies outside a campaign (PLAY and TESTING; bridge c9)
    let testing = crate::session_mode::of(Some(&path)).kind != crate::session_mode::Kind::Campaign;
    *seen = Some((path, len, modified, testing));
    testing
}
/// The loaded game's calendar window from its content files (the install, or the merged view of
/// its enabled mods), cached per executable; None when the files cannot be read.
fn game_calendar(exe: &str) -> Option<crate::calendar::Window> {
    type Seen = std::collections::HashMap<String, Option<crate::calendar::Window>>;
    static SEEN: std::sync::OnceLock<std::sync::Mutex<Seen>> = std::sync::OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(w) = seen.lock().ok()?.get(exe) {
        return *w;
    }
    let w = crate::launch::macos::game_content(exe)
        .ok()
        .and_then(|found| crate::calendar::content_window(&found.content));
    if let Ok(mut s) = seen.lock() {
        s.insert(exe.to_string(), w);
    }
    w
}
/// Read the loaded game's calendar for the date gate (calendar.rs) when a testing session still
/// needs it. Touches the process only for its identity (the executable path), so it runs where
/// the process is used anyway: at `initialize`, or after a call the gate refused.
fn resolve_game_calendar(process: Option<&dyn Process>) {
    if !crate::calendar::wants_game_window() {
        return;
    }
    if let Some(w) = process
        .and_then(|p| p.identity())
        .and_then(|i| game_calendar(&i.exe))
    {
        crate::calendar::set_game_window(Some(w));
    }
}
/// The catalogue shipped on this platform, also available before starting a game.
pub fn list_tools_offline() -> Value {
    let os = std::env::consts::OS;
    if matches!(os, "windows" | "linux") && !cfg!(feature = "dev-table") {
        return verified_reads::catalogue(os, tools(None));
    }
    full_catalogue()
}

/// The cross-platform inventory used to maintain the schema and classify every tool.
pub(crate) fn full_catalogue() -> Value {
    let mut value = tools(None);
    if let Some(list) = value["tools"].as_array_mut() {
        let more = crate::launch::macos::mac_tool_list();
        list.retain(|t| more.iter().all(|m| m["name"] != t["name"]));
        list.extend(more);
        list.extend(crate::test_tools::tools());
    }
    value
}
static PLAN_STATE: std::sync::Mutex<Option<crate::plan_run::State>> = std::sync::Mutex::new(None);
fn tools(commands: Option<&dyn Commands>) -> Value {
    let mut value = json!({"tools":[
        {"name":"hoi4_capabilities","description":"Verified runtime capabilities and explicit platform/build limitations.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}},
        {"name":"hoi4_overview","description":"Fresh owned-country process snapshot. Pure bounded reads; never pauses.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}},
        {"name":"hoi4_research","description":"Fresh own completed technology IDs with bounded pagination, and active raw research counters. Progress units, days remaining and eligibility remain unverified. Pure reads; never pauses.","inputSchema":{"type":"object","properties":{"offset":{"type":"integer","minimum":0,"maximum":8192},"limit":{"type":"integer","minimum":1,"maximum":100}},"additionalProperties":false}},
        {"name":"hoi4_input_geometry","description":"Read-only own GUI dimensions and scale diagnostics. Mac-only include_source_point adds witnessed cached ordinary SDL coordinates joined to the owned window; defaults off. No current event/frame, hit routing or input authorization.","inputSchema":{"type":"object","properties":{"include_source_point":{"type":"boolean","default":false}},"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"hoi4_research_slot_control","description":"One own research slot by current array index: conditional ordinary callback binding and raw typed renderer diagnostics. Optional include_geometry adds bounded Sprite cache and typed hierarchy observations. No guessed Background name, coordinates or input authorization.","inputSchema":{"type":"object","properties":{"slot":{"type":"integer","minimum":0,"maximum":31},"include_geometry":{"type":"boolean"}},"required":["slot"],"additionalProperties":false}},
        {"name":"hoi4_research_category","description":"Read-only exact public folder ID association with the current own research tree, named tab, dense selection index and ordinary callback. Optional raw Sprite diagnostics; no tab switch or input authorization.","inputSchema":{"type":"object","properties":{"folder_id":{"type":"string","minLength":1,"maxLength":256},"include_geometry":{"type":"boolean"}},"required":["folder_id"],"additionalProperties":false}},
        {"name":"hoi4_research_folders","description":"Fresh sorted exact installed public research-folder IDs for the verified Linux layout. Native macOS returns unsupported_platform before memory reads. Independent of open GUI; canonical keys only, with no aliases, eligibility, geometry or input authorization. Pure reads; never pauses.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"hoi4_research_ui","description":"Bounded own research slot widgets, selected slot, canonical technology Info windows, named ordinary research button state and exact render diagnostics. No eligibility, hit routing or input authorization.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}},
        {"name":"hoi4_army","description":"Bounded own-country divisions with observation-scoped full handles, selected own location joins and raw signed strength/organisation. No persistent IDs, normalized units, enemies or actions.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}},
        {"name":"hoi4_economy","description":"Own-country named factory trigger counts, civilian project capacity and signed fixed-point political power. On Linux and Windows also stability and war support as the top bar shows them (macOS: hoi4_country_status). Pure reads; UI totals and shortages unavailable.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}},
        {"name":"hoi4_production_lines","description":"Fresh own equipment-line collection only, validated in full before paging; default page 32. Exact Military/Naval snapshot-scoped opaque handles and signed active/damaged/requested factory counters. Unsupported types are metadata only, ownership unproved; completeness describes this collection's type coverage. Known owned lines can expose a base equipment type key after fresh canonical membership and variant/type checks; explicit unavailability covers unreviewed types. Custom variant identity, general production, allocation/idle capacity, eligibility and input authority unavailable. Each line also has `output` (macOS build): unit_cost (IC per unit), ic_last_day (IC put in on the last daily tick), units_per_day, progress (0..1 of the unit in progress, a ship's completion) with progress_ic and days_to_next_unit, units_left (null = runs until stopped), and for military lines efficiency (percent, mean of the working factory slots), efficiency_min, efficiency_cap (the line's cap with country modifiers and its organisation bonus), efficiency_start (a new line's start) and at_cap. Naval lines have no efficiency. Pure reads; never pauses.","inputSchema":{"type":"object","properties":{"offset":{"type":"integer","minimum":0,"maximum":2048,"default":0},"limit":{"type":"integer","minimum":1,"maximum":128,"default":32}},"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"hoi4_construction_queue","description":"Read-only preview of own construction collection, validated fully before paging. Exact Building/Railway types, reciprocal owner and snapshot-scoped full handles; named cost/produced/speed and factory counters. Building keys use fresh template catalog joins. Unknown types are metadata only. Progress ratio is unclamped produced/cost, not ETA or completion; optional include_location adds selected-building state/province IDs only for own-owned-and-controlled territory with reciprocal catalog/status joins. Default false avoids location reads. Optional include_ui requires the verified Linux layout and refuses native macOS before process reads; it implies location reads and joins visible-panel row text to exact own located building handles; displayed text may be stale and never authorizes input. It also reports owned construction selection modes 0/1/3 and canonical building key, independent of queued lines; selection does not prove placement eligibility or map routing. Railway paths, allocation and input remain unavailable. Run071 observed one advancing dockyard; Run072 observed its state/label with a late-lease protocol deviation. Selection, province and railway live validation pending. Never pauses.","inputSchema":{"type":"object","properties":{"include_location":{"type":"boolean","default":false},"include_ui":{"type":"boolean","default":false},"offset":{"type":"integer","minimum":0,"maximum":2048,"default":0},"limit":{"type":"integer","minimum":1,"maximum":128,"default":32}},"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"hoi4_research_node_detail","description":"One exact own current technology key: complete current-record ownership checks, target-only raw renderer/hierarchy and own detail-state diagnostics. Unrelated GUI is outside scope; no client rectangle or input authorization.","inputSchema":{"type":"object","properties":{"technology_id":{"type":"string","minLength":1,"maxLength":256}},"required":["technology_id"],"additionalProperties":false}},
        {"name":"hoi4_research_nodes","description":"Current own-tree nodes joined to public technology keys and conditional ordinary-control diagnostics. Full model validated before prefix filtering/pagination; default page 25. Visibility, eligibility and click routing unavailable. Pure reads; never pauses.","inputSchema":{"type":"object","properties":{"filter":{"type":"string","maxLength":128},"offset":{"type":"integer","minimum":0,"maximum":512},"limit":{"type":"integer","minimum":1,"maximum":100}},"additionalProperties":false}},
        {"name":"hoi4_focus_list","description":"Bounded own canonical focus keys; filter is a case-sensitive key prefix. Linux also reports own selected details; Mac reports catalog only. All own memberships and keys validated before pagination; branch visibility, eligibility and input authorization unavailable. Pure reads; never pauses.","inputSchema":{"type":"object","properties":{"filter":{"type":"string","maxLength":128},"offset":{"type":"integer","minimum":0,"maximum":4096},"limit":{"type":"integer","minimum":1,"maximum":100}},"additionalProperties":false}},
        {"name":"hoi4_focus_completed","description":"Preview: fresh own completed-focus membership from the current Linux engine predicate, with active key and bounded sorted pages. Independent of open GUI; all members validated before paging. Completion cause, repeat counts, changed/shared trees and eligibility unavailable. Bounded Linux Rhineland completion verified; other Focus trees and full campaigns unverified. Pure reads; never pauses.","inputSchema":{"type":"object","properties":{"offset":{"type":"integer","minimum":0,"maximum":4096},"limit":{"type":"integer","minimum":1,"maximum":100}},"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"hoi4_focus_search_state","description":"Read-only current own Focus search highlight and match counts for an exact canonical focus_id. Validates all search-cache/current-item joins before returning the selected key. A highlight is not an open detail, assignment or eligibility proof. Optional include_control adds exact own query text, listener and renderer diagnostics. Independent keyboard/text receiver identities are diagnostic; effective delivery and input authority remain unavailable.","inputSchema":{"type":"object","properties":{"focus_id":{"type":"string","minLength":1,"maxLength":128},"include_control":{"type":"boolean","default":false}},"required":["focus_id"],"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"hoi4_focus_node_detail","description":"Exact own focus key joined to complete current-item ownership and only the requested control/callback metadata. Optional raw Sprite/Text/Frame diagnostics; no input or eligibility authority.","inputSchema":{"type":"object","properties":{"focus_id":{"type":"string","minLength":1,"maxLength":128},"include_geometry":{"type":"boolean","default":false}},"required":["focus_id"],"additionalProperties":false}},
        {"name":"hoi4_focus_selected_detail","description":"Compact fresh exact own selected focus detail window. Start binding is window.start.ordinary_binding; the node symbol is a separate control. Refuses missing, different or multiple selected details. Optional existing raw renderer diagnostics; no client point, input or eligibility authority.","inputSchema":{"type":"object","properties":{"focus_id":{"type":"string","minLength":1,"maxLength":128},"include_geometry":{"type":"boolean","default":false}},"required":["focus_id"],"additionalProperties":false},"annotations":{"readOnlyHint":true}},
        {"name":"hoi4_technology_list","description":"Canonical loaded public technology IDs with bounded filtering/pagination. Catalog membership does not imply player research eligibility; available:true lists only techs not yet researched whose prerequisites are all researched, with start_years and details per tech from the game files (effects: every modifier it grants, nested unit/equipment stats as block.key; enables: equipment, subunits and buildings it unlocks; research_cost; categories); toward:[tech ids] adds, per id, the technologies not yet researched that lead to it (itself included, nearest first); enabling:[building, equipment or subunit ids] adds, per id, the technologies whose files unlock it (by), whether one is researched, and the path to the first (toward). Pure reads; never pauses.","inputSchema":{"type":"object","properties":{"available":{"type":"boolean"},"toward":{"type":"array","items":{"type":"string","maxLength":128},"maxItems":32},"enabling":{"type":"array","items":{"type":"string","maxLength":128},"maxItems":16},"filter":{"type":"string","maxLength":128},"offset":{"type":"integer","minimum":0,"maximum":8192},"limit":{"type":"integer","minimum":1,"maximum":100}},"additionalProperties":false}},
        {"name":"hoi4_wait_for","description":"Bounded server wait for own focus/research change, game date, research UI, or all explicit until_assignments targets. Assignment targets check the first sample too and mean active focus/current slot assignment, not completion over game time or a durable plan receipt. Choose one target family. Date/assignment waits pin the current owned worker and wake on its terminal disposition or owner retirement; lifecycle evidence is historical and proves no completion. A wait begun without a worker does not attach to a later plan. UI/assignment matches do not authorize input. Wall timeout returns only an explicitly historical earlier accepted sample; no late target is accepted. Never pauses.","inputSchema":{"type":"object","properties":{"timeout_seconds":{"type":"integer","minimum":1,"maximum":50},"until_date":{"type":"array","items":{"type":"integer"},"minItems":3,"maxItems":3},"until_assignments":{"type":"object","properties":{"focus_id":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_-]+$"},"research":{"type":"array","maxItems":32,"items":{"type":"object","properties":{"slot":{"type":"integer","minimum":0,"maximum":31},"technology_id":{"type":"string","minLength":1,"maxLength":256,"pattern":"^[A-Za-z0-9_]+$"}},"required":["slot","technology_id"],"additionalProperties":false}}},"anyOf":[{"required":["focus_id"]},{"required":["research"],"properties":{"research":{"minItems":1}}}],"additionalProperties":false},"until_research_ui":{"type":"object","properties":{"view":{"type":"string","enum":["panel","tree"]},"selected_slot":{"type":"integer","minimum":0,"maximum":31}},"required":["view"],"additionalProperties":false}},"additionalProperties":false}}
    ]});
    if let Some(list) = value["tools"].as_array_mut() {
        list.push(json!({"name":"hoi4_operations","description":"Read-only: intelligence operations against a target and whether each can be prepared now, decided without opening the agency. Definitions come from the running game's content (common/operations and common/operation_phases with mods layered): days, network strength, operatives, equipment and civilian factories, required and awarded tokens, allowed targets and the phase choices with their extra costs. Each operation is judged against the own state read from memory (network strength in the target = its strongest covered state, recruited operatives not on an operation, collaboration, ruling ideology and its rules, wars, the equipment stockpile, the install's DLCs): verdict.visible and verdict.ready are true | false | unknown; false lists every failing piece with a code (network_too_weak, not_enough_operatives, missing_token, not_allowed, unavailable, requirements_unmet, not_visible, not_a_target); waits_for lists equipment the stockpile lacks now (missing_equipment: Prepare still works and the preparation takes it as it arrives, so it delays the commencement); unknown names the triggers the server cannot read (flags, focuses, national coverage, other countries' affairs). target = a tag (default: every country with an own network); operations = keys to judge; include_hidden lists operations whose visible conditions fail. No input, no lease, never pauses.","inputSchema":{"type":"object","properties":{"target":{"type":"string","minLength":3,"maxLength":3},"operations":{"type":"array","items":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_]+$"},"maxItems":32},"include_hidden":{"type":"boolean"}},"additionalProperties":false},"annotations":{"readOnlyHint":true}}));
        list.push(json!({"name":"hoi4_focus_available","description":"Read-only: whether own national focuses can be started now, decided without opening the focus tree. The rules come from the focus files of the running game's content (the install with the enabled mods layered over it): prerequisites, mutually exclusive focuses and the available, bypass and allow_branch triggers, with scripted triggers expanded. They are judged against the own state read from memory: completed focuses, the loaded tree's keys, wars, the date, state owners and controllers, stability, war support, political power, manpower, factory counts, faction, overlord and subjects, researched technologies, and the install's DLCs. Each focus answers state available | unavailable | unknown: unavailable is certain and comes with why (the failing requirement in the game's own script words); unknown lists the triggers that cannot be read (ideas, flags, the ruling ideology, variables, leaders, other countries' affairs, any_/all_ scopes), and then only hoi4_focus_start can tell; bypass:true means taking the focus completes it at once without its reward. When the in-process module serves the picks family, the game's own answer is the go/no-go: each row then says state_source \"game\", keeps the script verdict as script_state and adds game {can_start, key (the game's own reason key, e.g. FOCUS_CANNOT_START, FOCUS_OTHER_IN_PROGRESS), part (prerequisites | mutually_exclusive | capitulated | branch_not_allowed | not_available | not_in_tree), needs_one_of / completed / other}; nothing is posted. No input, no lease, never pauses.","inputSchema":{"type":"object","properties":{"focuses":{"type":"array","items":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_-]+$"},"minItems":1,"maxItems":32}},"required":["focuses"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}));
        list.push(json!({"name":"hoi4_snapshot","description":"Everything an executor tick needs in one call, from one image of the game's memory taken in one game hour: sections clock, country, wars, armies, battles, supply, production, shortages, stockpile, construction, research, focus, events, alerts, diplomacy, fleets, air, commanders, occupation, mios, special_projects; by name only: orders (verdicts of hoi4_orders) and divisions (per own division: army, province, strength, organisation and its ratio, supply, the battle it fights in with side and engaged or reserve, organisation and strength change per game hour over 1 and 6 hours, the controllers of the neighbouring provinces with the foreign ones listed) and signals (typed happenings with a rising seq, derived from consecutive images of the divisions, wars and events sections: arrival, combat_start, combat_end, controller_changed, war_declared, capitulation, war_ended, event_window; ask for those sections too). Each section's body is exactly the answer of its read tool with default arguments, with a counter that rises only when the body changes; pass the counters you hold in `since` and an unchanged section comes back with body null. A section whose input bytes did not change is not read again. Every section carries its own game hour and item count. In a campaign or play session the sections show what the player's interface shows (view player); view full is for testing. A torn or stale image is an error (torn_read, stale_image), never an old answer. Pure read: no lease, no input, never pauses.","inputSchema":{"type":"object","properties":{"sections":{"type":"array","items":{"type":"string","maxLength":32},"maxItems":32},"since":{"type":"object"},"max_age_ms":{"type":"integer","minimum":0,"maximum":10000},"same_hour":{"type":"boolean"},"sized":{"type":"string","enum":["game"],"description":"game: sections sized to the game for the executor's lanes (every own battle up to the read's maximum, every production and construction line and completed focus by reading all pages); a section still cut short carries truncated"},"args":{"type":"object"},"view":{"type":"string","enum":["player","full"]}},"additionalProperties":false},"annotations":{"readOnlyHint":true}}));
        list.push(json!({"name":"hoi4_orders","description":"A list of orders in one call: each {id, tool, args} goes through its own order tool with every guard, in process only: no window, no click, no key, no zoom, no pause. An order kind without an in-process route, or a path that would need the mouse, is refused ui_route_only (send it alone). The call answers at once: an order whose effect is not visible yet is pending, and its verdict (applied, refused with a code, diverged, or never_ran two game hours after the post) comes in the orders section of the next newer hoi4_snapshot; verify wait keeps each tool's own settlement instead. Idempotent per request_id + order id.","inputSchema":{"type":"object","properties":{"orders":{"type":"array","minItems":1,"maxItems":256,"items":{"type":"object","properties":{"id":{"type":"string","maxLength":64},"tool":{"type":"string","maxLength":64},"args":{"type":"object"}},"required":["tool"]}},"verify_ms":{"type":"integer","minimum":0,"maximum":5000},"verify":{"type":"string","enum":["next_snapshot","wait"]},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["orders","request_id","lease_token"],"additionalProperties":false}}));
        list.push(json!({"name":"hoi4_step","description":"TESTS ONLY (testing session, RUN/lockstep.json, game paused; refused in campaigns): the lockstep test clock. Posts the orders as hoi4_orders does without waiting, advances `hours` game hours (1..744) through the in-process module's own hourly update and session drain (no input, no unpause), then answers the hoi4_snapshot of the hour reached: {hour, hours_run, orders, snapshot, ms, module}. after_load:true first drops everything that names an object address (image, sections and counters, pending orders, trends) after an in-session save load. Errors: test_mode_required, not_lockstep, not_paused, smoothing_on, step_refused.","inputSchema":{"type":"object","properties":{"orders":{"type":"array","maxItems":256,"items":{"type":"object"}},"hours":{"type":"integer","minimum":1,"maximum":744},"sections":{"type":"array","items":{"type":"string","maxLength":32},"maxItems":32},"since":{"type":"object"},"args":{"type":"object"},"after_load":{"type":"boolean"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"additionalProperties":false}}));
        list.push(json!({"name":"hoi4_observe","description":"What changed since your last look, from the server's watcher (it samples your own situation a few times a second): typed changes with a sequence number (event_opened, own_state_lost, war_started, army_moved, army_organisation_low, army_supply_low, army_plan_stopped, army_gone, alert_raised, research_slot_idle, focus_finished, peace_conference_opened ...; urgent ones marked) plus a short brief of now. Pass `since` = the `seq` of your previous reply; 0 gives the brief and the current seq. Optional kinds filter, urgent_only, limit. Pure read; answers at once even while an action runs.","inputSchema":{"type":"object","properties":{"since":{"type":"integer","minimum":0},"kinds":{"type":"array","items":{"type":"string"},"maxItems":32},"urgent_only":{"type":"boolean"},"limit":{"type":"integer","minimum":1,"maximum":200}},"additionalProperties":false}}));
        list.push(json!({"name":"hoi4_state_snapshot","description":"Everything the pure reads can see, in one call: the bodies of every read tool that takes no lease (overview, country status, economy and its detail, resources, production lines and shortages, stockpile, construction queue, research bonuses, doctrines, commanders, armies with their orders, supply per division, province and state, wars, war statistics, diplomacy, air wings and regions, fleets, convoys, occupation, intelligence, MIOs, special projects, division templates, the game's alert row, open events, completed focuses and the watcher's brief with its open omissions), each under reads.<key> with its read time in read_ms.<key>; a read that fails answers {error} in its place. `since` is passed to the watcher (hoi4_observe) so its typed changes since that sequence come too; `skip` leaves keys out. The state recorder takes one per game week. Pure read: no lease, no input, no panel, never pauses.","inputSchema":{"type":"object","properties":{"since":{"type":"integer","minimum":0},"skip":{"type":"array","items":{"type":"string","maxLength":64},"maxItems":64}},"additionalProperties":false},"annotations":{"readOnlyHint":true}}));
        list.push(json!({"name":"hoi4_autopilot","description":"Turn the resident executor on or off: while on, the server runs one standing-plan step (the same rules as hoi4_plan_run) whenever no request of yours is waiting, so routine play (events, research, focus, construction, production, armies, war rules) goes on between your turns without blocking you; your requests always go first. What it did appears in hoi4_observe as autopilot_action. An army you order yourself (any hoi4_army_* action) is left to you by its war rules for war.player_claim_seconds (default 300); release:[names] hands armies back at once. {enabled:false} stops it; {} returns its status.","inputSchema":{"type":"object","properties":{"enabled":{"type":"boolean"},"interval_ms":{"type":"integer","minimum":250,"maximum":10000},"release":{"type":"array","items":{"type":"string"},"maxItems":64},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["lease_token"],"additionalProperties":false}}));
        list.push(json!({"name":"hoi4_wait_change","description":"Block until a change after `since` arrives (optionally only given kinds or urgent ones), or until timeout_seconds (1-30) pass; then reply like hoi4_observe with woke_because change|timeout. `now.omissions` lists what the game marks actionable and is still open (item, days_open, the game's todo, the executor rule that owns it, that rule's dated note, note_contradicts_read), longest open first, so a wake needs no alert read. Use it instead of polling: the reply comes within a few hundred milliseconds of the change. Pure read; never pauses.","inputSchema":{"type":"object","properties":{"since":{"type":"integer","minimum":0},"kinds":{"type":"array","items":{"type":"string"},"maxItems":32},"urgent_only":{"type":"boolean"},"timeout_seconds":{"type":"integer","minimum":1,"maximum":30},"limit":{"type":"integer","minimum":1,"maximum":200}},"required":["since"],"additionalProperties":false}}));
    }
    value["tools"].as_array_mut().unwrap().push(json!({"name":"hoi4_factories","description":"Factories of every country in one read (Linux and Windows; on macOS use hoi4_states per country). Per tag: states owned; owned = civilian, military and naval factory levels in those states, as a save shows them; game_count = the numbers the script triggers num_of_civilian_factories, num_of_military_factories and num_of_naval_factories return (trade, subjects and occupation included). A country created during play is ?<index>. Pure read: no input, never pauses.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true}}));
    value["tools"].as_array_mut().unwrap().push(json!({"name":"hoi4_focus_input_probe","description":"Read-only Mac preview: witness the exact unfinished own Focus node in an already-open idle tree using the input binding. Optional include_pan also verifies complete obstacle geometry. Reports bounded logical payload-read counts and whole-observation time, with no controller, navigation, cursor movement, pause, eligibility or input authority. Other platforms explicitly refuse.","inputSchema":{"type":"object","properties":{"focus_id":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9_-]+$"},"include_pan":{"type":"boolean","default":false}},"required":["focus_id"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}));
    value["tools"]
        .as_array_mut()
        .unwrap()
        .push(crate::session_mode::tool());
    value["tools"]
        .as_array_mut()
        .unwrap()
        .push(construction::controls::tool());
    value["tools"]
        .as_array_mut()
        .unwrap()
        .push(construction::find_view::tool());
    value["tools"]
        .as_array_mut()
        .unwrap()
        .push(construction::target_snapshot::tool());
    value["tools"]
        .as_array_mut()
        .unwrap()
        .push(construction::mac_ui::tool());
    value["tools"]
        .as_array_mut()
        .unwrap()
        .push(construction::mac_panel::tool());
    value["tools"]
        .as_array_mut()
        .unwrap()
        .push(production_lines::control_snapshot::tool());
    value["tools"]
        .as_array_mut()
        .unwrap()
        .push(crate::testplan::tool());
    value["tools"]
        .as_array_mut()
        .unwrap()
        .push(crate::save_edit::tool());
    value["tools"]
        .as_array_mut()
        .unwrap()
        .push(crate::sim::tool());
    // analytics-1209 patch A: the analytics reads, only when the runtime was given the interpreter
    if let Some(extra) = crate::analytics_bridge::tool_list() {
        if let Some(list) = value["tools"].as_array_mut() {
            list.extend(extra);
        }
    }
    if let Some(commands) = commands {
        value["tools"]
            .as_array_mut()
            .unwrap()
            .extend(commands.tools());
        return value;
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(list) = value["tools"].as_array_mut() {
        list.extend(crate::launch::macos::reads::tools());
    }
    value
}
/// The server as hoi4_test's host: its own tool list and dispatcher, the game's folders.
struct TestHost<'a> {
    server: &'a Server,
    commands: Option<&'a dyn Commands>,
}
impl crate::testplan::Host for TestHost<'_> {
    fn tools(&self) -> Vec<Value> {
        tools(self.commands)["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name == crate::testplan::TOOL {
            return Err(Error::new(
                "invalid_arguments",
                "a test plan cannot call hoi4_test",
            ));
        }
        self.server.call(name, args, self.commands)
    }
    fn content(&self) -> Option<(std::path::PathBuf, Vec<(String, std::path::PathBuf)>)> {
        let process = self.server.process.as_ref()?;
        self.commands?.test_content(process.as_ref())
    }
    fn run_dir(&self) -> Option<std::path::PathBuf> {
        let plan = self.commands?.plan_path()?;
        plan.parent().map(std::path::Path::to_path_buf)
    }
    fn campaign(&self) -> bool {
        self.commands.is_some_and(|c| {
            crate::session_mode::of(c.plan_path().as_deref()).kind
                == crate::session_mode::Kind::Campaign
        })
    }
}
/// A read of one moment: when the running clock moves in the middle of it (`torn_read`), read again, at most
/// four times. At speed 5 one overview in five is torn.
fn one_moment<T>(mut read: impl FnMut() -> Result<T>) -> Result<T> {
    for _ in 0..3 {
        match read() {
            Err(e) if e.code == "torn_read" => {}
            answer => return answer,
        }
    }
    read()
}
/// Bounded whole-snapshot replacement for read-only construction tools, the same
/// policy as action pre-input reads: only torn_read, at most four reads.
fn read_only_recovered(producer: impl FnMut() -> Result<Value>) -> Result<Value> {
    use crate::construction_stage::read_recovery::{observe, Phase, Report};
    let mut report = Report::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    match observe(Phase::ReadOnly, deadline, producer, &mut report) {
        Ok(mut value) => {
            value["discarded_torn_snapshots"] = report.value("");
            Ok(value)
        }
        Err(error) => Err(report.with_error(error, "")),
    }
}
/// The tool answer as MCP content: the JSON as text, then any images a tool attached under
/// `screenshot::IMAGES_KEY` as MCP image items (taken out of the text so the JSON stays small).
fn content(mut value: Value) -> Value {
    let images = value
        .as_object_mut()
        .and_then(|o| o.remove(crate::screenshot::IMAGES_KEY))
        .and_then(|v| match v {
            Value::Array(a) => Some(a),
            _ => None,
        })
        .unwrap_or_default();
    let mut items = vec![json!({"type":"text","text":serde_json::to_string(&value).unwrap()})];
    items.extend(images.into_iter().filter(|i| i["type"] == "image"));
    json!({ "content": items })
}
/// A tool answer with where its milliseconds went in `_meta.phases_ms` (crate::call_ms), outside the content.
fn with_phases(mut result: Value, phases: Option<Value>) -> Value {
    if let (Some(p), Some(o)) = (phases, result.as_object_mut()) {
        o.insert("_meta".into(), json!({ "phases_ms": p }));
    }
    result
}
fn page_bounds(object: &serde_json::Map<String, Value>) -> Result<(usize, usize)> {
    let integer = |key: &str, default: u64, low: u64, high: u64| -> Result<usize> {
        let value = object
            .get(key)
            .map(|v| {
                v.as_u64()
                    .ok_or_else(|| Error::new("invalid_arguments", "Pagination must be integers"))
            })
            .transpose()?
            .unwrap_or(default);
        if !(low..=high).contains(&value) {
            return Err(Error::new("invalid_arguments", "Pagination exceeds bounds"));
        }
        Ok(value as usize)
    };
    Ok((
        integer("offset", 0, 0, 8192)?,
        integer("limit", 100, 1, 100)?,
    ))
}
fn fresh_wait_read<T, F>(
    start: Instant,
    timeout: Duration,
    rejected: &mut u64,
    read: F,
) -> Result<T>
where
    F: FnMut() -> Result<T>,
{
    fresh_wait_read_with(
        start,
        timeout,
        rejected,
        read,
        Instant::now,
        std::thread::sleep,
    )
}
fn fresh_wait_read_with<T>(
    start: Instant,
    timeout: Duration,
    rejected: &mut u64,
    read: impl FnMut() -> Result<T>,
    now: impl FnMut() -> Instant,
    sleep: impl FnMut(Duration),
) -> Result<T> {
    match bounded_wait_read_with(start, timeout, rejected, read, now, sleep)? {
        WaitRead::Fresh(value) => Ok(value),
        WaitRead::Deadline(refusal) => Err(refusal.error()),
    }
}
#[derive(Debug)]
enum WaitRead<T> {
    Fresh(T),
    // No late payload or context survives this outcome.
    Deadline(WaitDeadline),
}
#[derive(Clone, Copy, Debug)]
enum WaitDeadline {
    BeforeRead,
    TornExhausted,
    LateCompletion,
}
impl WaitDeadline {
    fn reason(self) -> &'static str {
        match self {
            Self::BeforeRead => "deadline_before_read",
            Self::TornExhausted => "no_stable_snapshot_before_deadline",
            Self::LateCompletion => "snapshot_completed_after_deadline",
        }
    }
    fn error(self) -> Error {
        Error::new(
            "unstable_observation",
            match self {
                Self::BeforeRead => {
                    "Fresh observation deadline reached; no further read or cached result"
                }
                Self::TornExhausted => {
                    "No stable snapshot within wait deadline; no stale result returned"
                }
                Self::LateCompletion => {
                    "Snapshot completed after wait deadline; no late target accepted"
                }
            },
        )
    }
}
fn bounded_wait_read<T>(
    start: Instant,
    timeout: Duration,
    rejected: &mut u64,
    read: impl FnMut() -> Result<T>,
) -> Result<WaitRead<T>> {
    bounded_wait_read_with(
        start,
        timeout,
        rejected,
        read,
        Instant::now,
        std::thread::sleep,
    )
}
fn bounded_wait_read_with<T>(
    start: Instant,
    timeout: Duration,
    rejected: &mut u64,
    mut read: impl FnMut() -> Result<T>,
    mut now: impl FnMut() -> Instant,
    mut sleep: impl FnMut(Duration),
) -> Result<WaitRead<T>> {
    loop {
        if now().saturating_duration_since(start) >= timeout {
            return Ok(WaitRead::Deadline(WaitDeadline::BeforeRead));
        }
        match read() {
            Err(e) if e.code == "torn_read" => {
                *rejected += 1;
                let remaining = timeout.saturating_sub(now().saturating_duration_since(start));
                if remaining.is_zero() {
                    return Ok(WaitRead::Deadline(WaitDeadline::TornExhausted));
                }
                sleep(remaining.min(Duration::from_millis(250)));
            }
            Ok(_) if now().saturating_duration_since(start) >= timeout => {
                return Ok(WaitRead::Deadline(WaitDeadline::LateCompletion));
            }
            result => return result.map(WaitRead::Fresh),
        }
    }
}
/// Only callers with an earlier timely, context-accepted snapshot may call this.
/// It reports historical timeout evidence, never a fresh or reached state.
fn historical_wait_timeout(
    state: Value,
    start: Instant,
    received: Instant,
    rejected: u64,
    refusal: Option<WaitDeadline>,
) -> Value {
    json!({"reasons":["wall_timeout"],"state":state,
        "state_historical":true,"current_state_verified":false,"input_authorized":false,
        "state_role":"last_snapshot_accepted_before_wait_deadline",
        "state_age_ms":received.elapsed().as_millis(),"state_age_basis":"time_since_accepted_snapshot",
        "elapsed_seconds":start.elapsed().as_secs_f64(),"rejected_torn_reads":rejected,
        "deadline_refusal":refusal.map(|d|json!({"reason":d.reason(),"fresh_read_error":d.error(),
            "late_snapshot_accepted":false,"late_target_accepted":false,"late_scope_accepted":false}))})
}
fn same_wait_context(
    before: &game::ClockContext,
    current: &game::ClockContext,
    last_date: i32,
) -> Result<()> {
    if before.player != current.player
        || before.playthrough_id != current.playthrough_id
        || before.anchors != current.anchors
        || before.difficulty != current.difficulty
        || before.historical_raw != current.historical_raw
        || current.date_raw < last_date
    {
        return Err(Error::new(
            "wait_context_changed",
            "Own campaign/player/anchors/settings/timeline changed during wait",
        ));
    }
    Ok(())
}
struct UiTarget {
    tree: bool,
    selected_slot: Option<u64>,
}
impl UiTarget {
    fn parse(value: &Value) -> Result<Self> {
        let object = value.as_object().ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "Research UI wait target must be an object",
            )
        })?;
        if object
            .keys()
            .any(|k| !["view", "selected_slot"].contains(&k.as_str()))
        {
            return Err(Error::new(
                "invalid_arguments",
                "Unknown research UI wait field",
            ));
        }
        let tree = match object.get("view").and_then(Value::as_str) {
            Some("panel") => false,
            Some("tree") => true,
            _ => {
                return Err(Error::new(
                    "invalid_arguments",
                    "Research UI view must be panel or tree",
                ))
            }
        };
        let selected_slot = object
            .get("selected_slot")
            .map(|v| {
                v.as_u64().filter(|n| *n < 32).ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "Selected own slot must be an integer 0..31",
                    )
                })
            })
            .transpose()?;
        Ok(Self {
            tree,
            selected_slot,
        })
    }
    fn reached(&self, value: &Value) -> bool {
        let (visible, hidden, mode) = if self.tree {
            ("ordinary_tree", "panel", 6)
        } else {
            ("panel", "ordinary_tree", 5)
        };
        value["active_mode_raw"] == mode
            && value[visible]["materialized"] == true
            && value[visible]["visible_predicate"] == true
            && (value[hidden]["materialized"] == false
                || value[hidden]["visible_predicate"] == false)
            && self
                .selected_slot
                .is_none_or(|v| value["selected_slot"].as_u64() == Some(v))
    }
}
fn same_ui_context(
    before: &research_ui::UiContext,
    current: &research_ui::UiContext,
    last_date: i32,
) -> Result<()> {
    same_wait_context(&before.campaign, &current.campaign, last_date)?;
    if before.anchors != current.anchors || before.slots != current.slots {
        return Err(Error::new(
            "wait_context_changed",
            "Own research UI or slot identities changed during wait",
        ));
    }
    Ok(())
}
impl Server {
    fn process(&self) -> Result<&dyn Process> {
        self.process
            .as_ref()
            .map(|p| p.as_ref() as &dyn Process)
            .ok_or_else(|| {
                Error::new(
                    "capability_unavailable",
                    self.unavailable
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_else(|| "No owned session manifest; use --session".into()),
                )
            })
    }
    fn overview(&self) -> Result<Value> {
        let process = self.process()?;
        one_moment(|| game::snapshot(process))
    }
    fn wait_ui(&self, target: UiTarget, timeout: Duration) -> Result<Value> {
        let start = Instant::now();
        let mut rejected = 0;
        let (mut current, baseline) = fresh_wait_read(start, timeout, &mut rejected, || {
            research_ui::wait_snapshot(self.process()?)
        })?;
        if target
            .selected_slot
            .is_some_and(|slot| slot as usize >= baseline.slots.len())
        {
            return Err(Error::new(
                "invalid_arguments",
                "Selected slot exceeds fresh own slot count",
            ));
        }
        let mut last_date = baseline.campaign.date_raw;
        let mut current_received = Instant::now();
        loop {
            if start.elapsed() >= timeout {
                let mut value =
                    historical_wait_timeout(current, start, current_received, rejected, None);
                value["condition_meaning"] = json!("active view and local visibility predicates; no hit routing or input authorization");
                return Ok(value);
            }
            let reached = target.reached(&current);
            if reached && start.elapsed() < timeout {
                return Ok(
                    json!({"reasons":["research_ui_reached"],"state":current,"condition_meaning":"active view and local visibility predicates; no hit routing or input authorization","elapsed_seconds":start.elapsed().as_secs_f64(),"rejected_torn_reads":rejected,"state_age_ms":current_received.elapsed().as_millis()}),
                );
            }
            crate::phase::sleep(
                Duration::from_millis(250).min(timeout.saturating_sub(start.elapsed())),
            );
            if start.elapsed() >= timeout {
                continue;
            }
            let outcome = bounded_wait_read(start, timeout, &mut rejected, || {
                let sample = research_ui::wait_snapshot(self.process()?)?;
                // Refuse a real changed scope even if the read completed late.
                same_ui_context(&baseline, &sample.1, last_date)?;
                Ok(sample)
            })?;
            let (value, context) = match outcome {
                WaitRead::Fresh(sample) => sample,
                WaitRead::Deadline(refusal) => {
                    let mut value = historical_wait_timeout(
                        current,
                        start,
                        current_received,
                        rejected,
                        Some(refusal),
                    );
                    value["condition_meaning"] = json!("active view and local visibility predicates; no hit routing or input authorization");
                    return Ok(value);
                }
            };
            last_date = context.campaign.date_raw;
            current = value;
            current_received = Instant::now();
        }
    }
    /// Every tool call: the visibility rule of the session (visibility.rs, bridge c9) around the call.
    /// In a campaign or a play session, arguments that ask for hidden state are refused before any read
    /// and answers are reduced to what the player's interface shows; test mode is unrestricted.
    fn call(&self, name: &str, args: &Value, commands: Option<&dyn Commands>) -> Result<Value> {
        let class = crate::visibility::class_of(name);
        // F80 (live zs c5): a test tool in a campaign is refused here, before any adapter or skill step runs it
        if class == Some(crate::visibility::Class::Test) {
            crate::session_mode::refuse_in_campaign(name, session_kind(commands))?;
        }
        // review 1210 finding 7: a tool with no class is refused outside TESTING (the most restricted default)
        if class.is_none()
            && !crate::analytics_bridge::is_analytics(name)
            && crate::visibility::applies(session_kind(commands))
        {
            return Err(Error::new(
                "unclassified_tool",
                format!("{name} has no visibility class (visibility.rs POLICY); refused outside a testing session"),
            ));
        }
        if class != Some(crate::visibility::Class::Restricted) {
            return self.call_unscoped(name, args, commands);
        }
        if !crate::visibility::applies(session_kind(commands)) {
            return self.call_unscoped(name, args, commands);
        }
        crate::visibility::check(name, args)?;
        let mut out = self.call_unscoped(name, args, commands)?;
        let player = if name == "hoi4_factories" {
            // Use the tag from this snapshot. A second read or a cached player can
            // belong to another country if a load finishes between the two.
            out["player"].as_str().map(str::to_string)
        } else if crate::visibility::needs_player(name) {
            self.process.as_ref().and_then(|p| {
                let read = crate::game::snapshot(p.as_ref())
                    .ok()
                    .and_then(|v| v["player"].as_str().map(str::to_string));
                if read.is_none() {
                    eprintln!("[visibility] {name}: the player's tag read failed; the tag this process last read stands in");
                }
                crate::visibility::player_for(p.image_base(), read)
            })
        } else {
            None
        };
        crate::visibility::reduce(name, &mut out, player.as_deref())?;
        Ok(out)
    }
    fn call_unscoped(
        &self,
        name: &str,
        args: &Value,
        commands: Option<&dyn Commands>,
    ) -> Result<Value> {
        // the date gate follows the session: a testing session reads the loaded game's own
        // calendar, a campaign keeps the verified window (calendar.rs); plan file only, no
        // process access here
        crate::calendar::set_testing(testing_session(commands));
        let object = args
            .as_object()
            .ok_or_else(|| Error::new("invalid_arguments", "Tool arguments must be an object"))?;
        match name {
            "hoi4_capabilities" if object.is_empty() => Ok(
                json!({"runtime":"rust","platform":std::env::consts::OS,"owned_session_bound":self.process.is_some(),"unavailable":self.unavailable,"observations":["own_production_controls","own_construction_controls","own_construction_queue","own_equipment_production_lines","public_research_folder_catalog","own_research_category_associations","own_research_slot_callback_diagnostics","own_division_snapshot_identifiers","own_economy_trigger_counts","own_focus","own_research","clock","bounded_wait","technology_definitions","gui_input_diagnostics","own_research_ui_diagnostics","own_current_research_nodes","own_research_node_detail_diagnostics","own_focus_catalog_ui","own_focus_selected_detail","own_focus_completion_membership","own_focus_search_selection"],"commands":commands.map(|c| c.capabilities()).unwrap_or_else(|| json!("unavailable: no verified input binding")),"unverified_observations":["own_production_controls","own_construction_controls","own_construction_queue","own_equipment_production_lines","own_research_category_associations"],"bounded_observation_validation":{"own_construction_queue":"run071: one dockyard identity and produced-work advancement; run072: state56 and stored UI label, late-lease deviation. Selection, province, railway and precise numeric UI comparison unverified","own_focus_completion_membership":"run052: actual Rhineland completion on the supported Linux build","own_focus_search_selection":"run068: exact query, six canonical matches, three ordinary Tab steps and View"},"native_transactions":"unavailable: failed posting path quarantined","default_mode":"play","session_kinds":"play (default without a plan: the player's own view, test tools refused), testing (explicit: HOI4_TEST_MODE=1, session.json test_mode, or a plan with mode test; every tool and observation) and campaign (a standing plan; test tools refused: test_tool_not_in_campaign); see hoi4_session","mod_qa":"testing session (switch it on: HOI4_TEST_MODE=1 or \"test_mode\": true in the run directory's session.json): hoi4_console, hoi4_eval_effect, hoi4_fire_event, hoi4_logs (macOS command adapter)","windows_macos":"unverified native adapters"}),
            ),
            "hoi4_state_snapshot" => self.state_snapshot(object, commands),
            "hoi4_snapshot" => {
                let process = self.process.as_ref().ok_or_else(|| {
                    Error::new("capability_unavailable", "Owned process required")
                })?;
                // the view is the session's, enforced here once: in a campaign or play session the
                // sections pass the visibility rule (fog of war); `view:"full"` only in testing
                let player_view = crate::visibility::applies(session_kind(commands));
                if object.get("view").and_then(Value::as_str) == Some("full") && player_view {
                    return Err(Error::new(
                        "hidden_by_fog",
                        "view full is for testing sessions and the post-mortem; a campaign or play session sees what the player sees",
                    ));
                }
                if let Some(v) = object.get("view") {
                    if !matches!(v.as_str(), Some("player" | "full")) {
                        return Err(Error::new("invalid_arguments", "view: player or full"));
                    }
                }
                crate::image::store().set_view(!player_view);
                let clock = || self.overview();
                let call = |tool: &str, a: &Value| self.call(tool, a, commands);
                crate::image_route::snapshot(process.as_ref(), object, &clock, &call)
            }
            "hoi4_orders" => {
                let call = |tool: &str, a: &Value| self.call(tool, a, commands);
                // the orders the module lane takes run first and post together; the ones that wait for the input
                // controller run apart, after them (image_route::orders_on_lanes)
                let lane =
                    |tool: &str, a: &Value| commands.is_some_and(|c| c.order_lane_takes(tool, a));
                crate::image_route::orders_on_lanes(object, &call, &lane, crate::image::flusher())
            }
            "hoi4_step" => {
                let process = self.process.as_ref().ok_or_else(|| {
                    Error::new("capability_unavailable", "Owned process required")
                })?;
                // tests only: a testing session, RUN/lockstep.json written by the launcher, the game paused
                let gate = || -> Result<()> {
                    if session_kind(commands) != crate::session_mode::Kind::Testing {
                        return Err(Error::new(
                            "test_mode_required",
                            "hoi4_step is a test clock: testing sessions only",
                        ));
                    }
                    let marked = commands
                        .and_then(|c| c.plan_path())
                        .and_then(|p| p.parent().map(|d| d.join("lockstep.json")))
                        .or_else(|| {
                            std::env::var_os("HOI4_RUN_DIR")
                                .map(|d| std::path::PathBuf::from(d).join("lockstep.json"))
                        })
                        .and_then(|f| std::fs::read_to_string(f).ok())
                        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                        .is_some_and(|v| v["lockstep"] == json!(true));
                    if !marked {
                        return Err(Error::new(
                            "not_lockstep",
                            "no RUN/lockstep.json with lockstep true (the launcher writes it with HOI4_LOCKSTEP=1)",
                        ));
                    }
                    if self.overview()?["paused"] != json!(true) {
                        return Err(Error::new(
                            "not_paused",
                            "the game runs: a lockstep step needs it paused (a running clock would race the step)",
                        ));
                    }
                    Ok(())
                };
                let call = |tool: &str, a: &Value| self.call(tool, a, commands);
                let snap = |a: &serde_json::Map<String, Value>| {
                    crate::image::store().set_view(true);
                    let clock = || self.overview();
                    crate::image_route::snapshot(process.as_ref(), a, &clock, &call)
                };
                crate::image_route::step(object, &gate, &call, &snap)
            }
            "hoi4_session"
                if object.len() == 1 && object.get("probe_automation") == Some(&json!(true)) =>
            {
                Ok(crate::session_mode::probe_automation())
            }
            "hoi4_session" if object.is_empty() => {
                let plan = commands.and_then(|c| c.plan_path());
                let dir = plan.as_deref().and_then(std::path::Path::parent);
                Ok(crate::session_mode::status(dir, plan.as_deref()))
            }
            "hoi4_overview" if object.is_empty() => {
                // the snapshot knows only the default (play); the session itself comes from the plan file and the
                // test-mode switch (session_mode.rs), as hoi4_session reports it
                let mut out = self.overview()?;
                out["session_mode"] = json!(session_label(session_kind(commands)));
                Ok(out)
            }
            "hoi4_autopilot" => {
                let known = [
                    "enabled",
                    "interval_ms",
                    "release",
                    "request_id",
                    "lease_token",
                ];
                if object.keys().any(|k| !known.contains(&k.as_str())) {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Unknown autopilot argument",
                    ));
                }
                if commands.and_then(|c| c.plan_path()).is_none() {
                    return Err(Error::new(
                        "autopilot_unavailable",
                        "No standing plan in this server (needs the owned input session)",
                    ));
                }
                let pilot = crate::autopilot::autopilot();
                match object.get("enabled").and_then(Value::as_bool) {
                    Some(true) => {
                        let token = object
                            .get("lease_token")
                            .and_then(Value::as_str)
                            .ok_or_else(|| {
                                Error::new("invalid_arguments", "lease_token required")
                            })?;
                        let ms = object
                            .get("interval_ms")
                            .and_then(Value::as_u64)
                            .unwrap_or(1000);
                        pilot.enable(token, Duration::from_millis(ms.clamp(250, 10_000)));
                    }
                    Some(false) => pilot.disable(),
                    None => {}
                }
                if let Some(list) = object.get("release").and_then(Value::as_array) {
                    let armies: Vec<String> = list
                        .iter()
                        .filter_map(|a| a.as_str().map(str::to_string))
                        .collect();
                    pilot.release(&armies);
                }
                Ok(pilot.status())
            }
            "hoi4_observe" | "hoi4_wait_change" => {
                let known = ["since", "kinds", "urgent_only", "limit", "timeout_seconds"];
                if object.keys().any(|k| !known.contains(&k.as_str()))
                    || (name == "hoi4_observe" && object.contains_key("timeout_seconds"))
                {
                    return Err(Error::new("invalid_arguments", "Unknown observe argument"));
                }
                let feed = crate::watch::feed();
                if !feed.running() {
                    return Err(Error::new(
                        "watcher_unavailable",
                        "The change watcher is not running in this server (it needs a bound input session: macOS --mac-input, Linux --bind-management)",
                    ));
                }
                let since = object.get("since").and_then(Value::as_u64).unwrap_or(0);
                let kinds: Vec<String> = object
                    .get("kinds")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|k| k.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let urgent = object
                    .get("urgent_only")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let limit = object
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(50)
                    .clamp(1, 200) as usize;
                if name == "hoi4_observe" {
                    Ok(feed.observe(since, &kinds, urgent, limit))
                } else {
                    let secs = object
                        .get("timeout_seconds")
                        .and_then(Value::as_u64)
                        .unwrap_or(15)
                        .clamp(1, 30);
                    Ok(feed.wait(
                        since,
                        &kinds,
                        urgent,
                        std::time::Duration::from_secs(secs),
                        limit,
                    ))
                }
            }
            "hoi4_research" => {
                if object
                    .keys()
                    .any(|k| !["offset", "limit"].contains(&k.as_str()))
                {
                    return Err(Error::new("invalid_arguments", "Unknown research argument"));
                }
                let (offset, limit) = page_bounds(object)?;
                research::page(self.process()?, offset, limit)
            }
            "hoi4_research_folders" => {
                if !object.is_empty() {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Research folder catalog accepts no arguments",
                    ));
                }
                research_folders::snapshot(self.process()?)
            }
            "hoi4_focus_completed" => {
                if object
                    .keys()
                    .any(|k| !matches!(k.as_str(), "offset" | "limit"))
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Unknown completed focus argument",
                    ));
                }
                let (offset, limit) = page_bounds(object)?;
                if offset > 4096 {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Completed focus offset exceeds bound",
                    ));
                }
                own_focus::completion_snapshot(self.process()?, offset, limit)
            }
            "hoi4_focus_available" => {
                // live F70 (-zq): an extra argument was answered "focuses must list 1 to 32 focus keys"
                if let Some(bad) = object.keys().find(|k| k.as_str() != "focuses") {
                    return Err(Error::new(
                        "invalid_arguments",
                        format!("Unexpected input argument {bad:?}; this tool takes: focuses"),
                    ));
                }
                let focuses: Vec<String> = match object.get("focuses").and_then(Value::as_array) {
                    Some(list) if (1..=32).contains(&list.len()) => list
                        .iter()
                        .map(|v| {
                            v.as_str()
                                .filter(|key| {
                                    !key.is_empty()
                                        && key.len() <= 128
                                        && key.bytes().all(|b| {
                                            b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
                                        })
                                })
                                .map(str::to_string)
                        })
                        .collect::<Option<_>>()
                        .ok_or_else(|| Error::new("invalid_arguments", "Invalid focus key"))?,
                    _ => {
                        return Err(Error::new(
                            "invalid_arguments",
                            "focuses must list 1 to 32 focus keys",
                        ))
                    }
                };
                let exe = self
                    .process()?
                    .identity()
                    .map(|i| i.exe.clone())
                    .ok_or_else(|| {
                        Error::new("map_data_unavailable", "Game identity unavailable")
                    })?;
                let (content, dlcs) = focus_content(&exe)?;
                let catalog = crate::focus_rules::Catalog::load(&content);
                if catalog.is_empty() {
                    return Err(Error::new(
                        "map_data_unavailable",
                        "No focus files in the game content",
                    ));
                }
                let tools = Reads {
                    server: self,
                    commands,
                };
                use crate::plan_run::Tools as _;
                // Without a date the date triggers are unknown.
                let now = tools
                    .call("hoi4_overview", &json!({}))
                    .ok()
                    .and_then(|overview| overview["date"]["raw"].as_i64())
                    .unwrap_or(-1);
                let mut ctx = crate::plan_predicate::Ctx::new(&tools, now);
                let wars = ctx.war_enemies();
                let facts = crate::focus_rules::live::Live::new(&mut ctx, Some(&dlcs));
                let mut report = crate::focus_rules::live::report(&catalog, &facts, &focuses, wars);
                // what completing each focus should change (its reward through the events it
                // sends): the focus lane reads it back after completion (outcome rows)
                let events = crate::focus_rules::effects::Events::load(&content);
                crate::focus_rules::live::add_expected(&mut report, &catalog, &events);
                // bridge c9 slice 2: the game's own "can start" and its reason, asked through the in-process module
                // (nothing posted), is the go/no-go where it answers; the script reading stays the fallback
                let answers = crate::launch::macos::focus_game_answers(self.process()?, &focuses);
                crate::launch::macos::merge_focus_answers(&mut report, answers);
                Ok(report)
            }
            "hoi4_operations" => {
                if object
                    .keys()
                    .any(|k| !matches!(k.as_str(), "target" | "operations" | "include_hidden"))
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "hoi4_operations takes target, operations and include_hidden",
                    ));
                }
                let target = match object.get("target") {
                    None => None,
                    Some(Value::String(t))
                        if t.len() == 3
                            && t.bytes()
                                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) =>
                    {
                        Some(t.clone())
                    }
                    Some(_) => {
                        return Err(Error::new(
                            "invalid_arguments",
                            "target must be a three-letter tag",
                        ))
                    }
                };
                let only: Vec<String> = match object.get("operations") {
                    None => Vec::new(),
                    Some(Value::Array(list)) if list.len() <= 32 => list
                        .iter()
                        .map(|v| {
                            v.as_str()
                                .filter(|k| {
                                    !k.is_empty()
                                        && k.len() <= 128
                                        && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                                })
                                .map(str::to_string)
                        })
                        .collect::<Option<_>>()
                        .ok_or_else(|| Error::new("invalid_arguments", "Invalid operation key"))?,
                    Some(_) => {
                        return Err(Error::new(
                            "invalid_arguments",
                            "operations must list up to 32 keys",
                        ))
                    }
                };
                let include_hidden = match object.get("include_hidden") {
                    None => false,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => {
                        return Err(Error::new(
                            "invalid_arguments",
                            "include_hidden must be boolean",
                        ))
                    }
                };
                let exe = self
                    .process()?
                    .identity()
                    .map(|i| i.exe.clone())
                    .ok_or_else(|| {
                        Error::new("map_data_unavailable", "Game identity unavailable")
                    })?;
                let (content, dlcs) = focus_content(&exe)?;
                let catalog = crate::operation_rules::Catalog::load(&content);
                if catalog.operations.is_empty() {
                    return Err(Error::new(
                        "map_data_unavailable",
                        "No operation files in the game content",
                    ));
                }
                for key in &only {
                    if catalog.operation(key).is_none() {
                        return Err(Error::new(
                            "unknown_operation",
                            format!("No operation {key} in the game content"),
                        ));
                    }
                }
                let tools = Reads {
                    server: self,
                    commands,
                };
                let live = crate::operation_rules::live::Live::read(&tools, Some(&dlcs))?;
                let targets = match target {
                    Some(t) => vec![t],
                    None => live.network_targets(),
                };
                Ok(crate::operation_rules::live::report(
                    &catalog,
                    &live,
                    &targets,
                    &only,
                    include_hidden,
                ))
            }
            "hoi4_focus_input_probe" => {
                if !object.contains_key("focus_id")
                    || object
                        .keys()
                        .any(|key| key != "focus_id" && key != "include_pan")
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Canonical focus_id and optional include_pan required",
                    ));
                }
                let key = object["focus_id"]
                    .as_str()
                    .ok_or_else(|| Error::new("invalid_arguments", "focus_id must be a string"))?;
                own_focus::validate_key(key)
                    .map_err(|e| Error::new("invalid_arguments", e.message))?;
                let include_pan = match object.get("include_pan") {
                    None => false,
                    Some(Value::Bool(value)) => *value,
                    _ => {
                        return Err(Error::new(
                            "invalid_arguments",
                            "include_pan must be boolean",
                        ))
                    }
                };
                #[cfg(target_os = "macos")]
                {
                    crate::launch::macos::focus_input_probe(self.process()?, key, include_pan)
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let _ = (key, include_pan);
                    Err(Error::new(
                        "unsupported_platform",
                        "Focus input-binding probe is reviewed only for macOS",
                    ))
                }
            }
            "hoi4_input_geometry" => {
                if object.keys().any(|key| key != "include_source_point") {
                    return Err(Error::new("invalid_arguments", "Unknown geometry argument"));
                }
                let include = object
                    .get("include_source_point")
                    .unwrap_or(&Value::Bool(false))
                    .as_bool()
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "include_source_point must be boolean")
                    })?;
                gui::input_geometry_with_source(self.process()?, include)
            }
            "hoi4_research_slot_control" => {
                if !object.contains_key("slot")
                    || object
                        .keys()
                        .any(|k| !matches!(k.as_str(), "slot" | "include_geometry"))
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Own slot and optional include_geometry arguments required",
                    ));
                }
                let slot = object["slot"].as_u64().filter(|v| *v < 32).ok_or_else(|| {
                    Error::new("invalid_arguments", "Bounded own slot integer required")
                })?;
                let geometry = object
                    .get("include_geometry")
                    .map(|v| {
                        v.as_bool().ok_or_else(|| {
                            Error::new("invalid_arguments", "include_geometry must be boolean")
                        })
                    })
                    .transpose()?
                    .unwrap_or(false);
                if geometry {
                    research_ui::slot_control_geometry(self.process()?, slot as usize)
                } else {
                    research_ui::slot_control_snapshot(self.process()?, slot as usize)
                }
            }
            "hoi4_research_category" => {
                if object
                    .keys()
                    .any(|k| k != "folder_id" && k != "include_geometry")
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Folder ID and optional geometry flag only",
                    ));
                }
                let key = object
                    .get("folder_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "Bounded public folder ID required")
                    })?;
                let geometry = match object.get("include_geometry") {
                    None => false,
                    Some(Value::Bool(v)) => *v,
                    _ => {
                        return Err(Error::new(
                            "invalid_arguments",
                            "Boolean geometry flag required",
                        ))
                    }
                };
                Ok(research_ui::category_with_geometry_owned(self.process()?, key, geometry)?.0)
            }
            "hoi4_research_ui" => {
                if !object.is_empty() {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Research UI accepts no arguments",
                    ));
                }
                research_ui::snapshot(self.process()?)
            }
            "hoi4_army" => {
                if !object.is_empty() {
                    return Err(Error::new("invalid_arguments", "Army accepts no arguments"));
                }
                let process = self.process()?;
                one_moment(|| army::snapshot(process))
            }
            "hoi4_factories" => {
                if !object.is_empty() {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Factories accepts no arguments",
                    ));
                }
                let process = self.process()?;
                one_moment(|| crate::factories::snapshot(process))
            }
            "hoi4_economy" => {
                if !object.is_empty() {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Economy accepts no arguments",
                    ));
                }
                let process = self.process()?;
                one_moment(|| economy::snapshot(process))
            }
            "hoi4_production_controls" => {
                if object.keys().any(|k| {
                    !matches!(
                        k.as_str(),
                        "line_handle" | "equipment_id" | "include_geometry"
                    )
                }) {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Only line_handle, equipment_id and include_geometry accepted",
                    ));
                }
                let handle = object
                    .get("line_handle")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::new("invalid_arguments", "line_handle required"))?;
                let key = object
                    .get("equipment_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::new("invalid_arguments", "equipment_id required"))?;
                production_lines::control_snapshot::validate_target(handle, key)?;
                let geometry = object
                    .get("include_geometry")
                    .map(Value::as_bool)
                    .unwrap_or(Some(false))
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "include_geometry must be boolean")
                    })?;
                let process = self.process()?;
                read_only_recovered(|| {
                    production_lines::control_snapshot::snapshot(process, handle, key, geometry)
                })
            }
            "hoi4_construction_panel_probe" => {
                if object.keys().any(|key| {
                    !["include_geometry", "include_routing", "include_shortcut"]
                        .contains(&key.as_str())
                }) {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Only include_geometry, include_routing and include_shortcut accepted",
                    ));
                }
                let geometry = object
                    .get("include_geometry")
                    .map(Value::as_bool)
                    .unwrap_or(Some(false))
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "include_geometry must be boolean")
                    })?;
                let routing = object
                    .get("include_routing")
                    .map(Value::as_bool)
                    .unwrap_or(Some(false))
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "include_routing must be boolean")
                    })?;
                construction::mac_panel::validate_options(geometry, routing)?;
                let shortcut = object
                    .get("include_shortcut")
                    .map(Value::as_bool)
                    .unwrap_or(Some(false))
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "include_shortcut must be boolean")
                    })?;
                let process = self.process()?;
                read_only_recovered(|| {
                    construction::mac_panel::snapshot_with_options(
                        process,
                        construction::mac_panel::Options {
                            geometry,
                            routing,
                            shortcut,
                        },
                    )
                })
            }
            "hoi4_construction_target" | "hoi4_construction_ui_probe" => {
                let ui_probe = name == "hoi4_construction_ui_probe";
                if object.keys().any(|k| {
                    k != "building_id"
                        && k != "state_id"
                        && !(ui_probe
                            && matches!(
                                k.as_str(),
                                "include_callback" | "include_geometry" | "include_routing"
                            ))
                        && (ui_probe || k != "include_map_point")
                }) {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Only building_id, state_id and this observation's documented optional flags accepted",
                    ));
                }
                let key = object
                    .get("building_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::new("invalid_arguments", "building_id required"))?;
                construction::controls::validate_key(key)?;
                let state = construction::find_view::validate_state_id(
                    object
                        .get("state_id")
                        .and_then(Value::as_i64)
                        .ok_or_else(|| {
                            Error::new("invalid_arguments", "state_id must be an integer")
                        })?,
                )?;
                let flag = |key| {
                    object
                        .get(key)
                        .map(Value::as_bool)
                        .unwrap_or(Some(false))
                        .ok_or_else(|| {
                            Error::new("invalid_arguments", format!("{key} must be boolean"))
                        })
                };
                let callback = flag("include_callback")?;
                let geometry = flag("include_geometry")?;
                let routing = flag("include_routing")?;
                let map_point = flag("include_map_point")?;
                construction::mac_panel::validate_options(geometry, routing)?;
                let process = self.process()?;
                read_only_recovered(|| {
                    if ui_probe {
                        construction::mac_ui::snapshot_with_options(
                            process,
                            key,
                            state,
                            construction::mac_ui::Options {
                                callback,
                                geometry,
                                routing,
                            },
                        )
                    } else {
                        construction::target_snapshot::snapshot_with_map_point(
                            process, key, state, map_point,
                        )
                    }
                })
            }
            "hoi4_construction_controls" => {
                if object
                    .keys()
                    .any(|k| k != "building_id" && k != "include_geometry")
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Only building_id and include_geometry accepted",
                    ));
                }
                let key = object
                    .get("building_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::new("invalid_arguments", "building_id required"))?;
                construction::controls::validate_key(key)?;
                let geometry = object
                    .get("include_geometry")
                    .map(Value::as_bool)
                    .unwrap_or(Some(false))
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "include_geometry must be boolean")
                    })?;
                let process = self.process()?;
                read_only_recovered(|| construction::controls::snapshot(process, key, geometry))
            }
            "hoi4_construction_find_view" => {
                if object
                    .keys()
                    .any(|k| k != "state_id" && k != "include_focus")
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Only state_id and include_focus accepted",
                    ));
                }
                let state = match object.get("state_id") {
                    None => None,
                    Some(v) => Some(construction::find_view::validate_state_id(
                        v.as_i64().ok_or_else(|| {
                            Error::new("invalid_arguments", "state_id must be an integer")
                        })?,
                    )?),
                };
                let focus = object
                    .get("include_focus")
                    .unwrap_or(&Value::Bool(false))
                    .as_bool()
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "include_focus must be boolean")
                    })?;
                let process = self.process()?;
                read_only_recovered(|| {
                    construction::find_view::snapshot_with_options(process, state, focus)
                })
            }
            "hoi4_production_lines" | "hoi4_construction_queue" => {
                if object.keys().any(|k| {
                    k != "offset"
                        && k != "limit"
                        && !(name == "hoi4_construction_queue"
                            && (k == "include_location" || k == "include_ui"))
                }) {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Unknown production page argument",
                    ));
                }
                let integer = |key: &str, default, low, high| {
                    object
                        .get(key)
                        .map_or(Some(default), Value::as_u64)
                        .filter(|v| (low..=high).contains(v))
                        .map(|v| v as usize)
                        .ok_or_else(|| {
                            Error::new("invalid_arguments", "Production page exceeds bounds")
                        })
                };
                let offset = integer("offset", 0, 0, 2048)?;
                let limit = integer("limit", 32, 1, 128)?;
                if name == "hoi4_construction_queue" {
                    let include_location = object
                        .get("include_location")
                        .map_or(Some(false), Value::as_bool)
                        .ok_or_else(|| {
                            Error::new("invalid_arguments", "include_location must be boolean")
                        })?;
                    let include_ui = object
                        .get("include_ui")
                        .map_or(Some(false), Value::as_bool)
                        .ok_or_else(|| {
                            Error::new("invalid_arguments", "include_ui must be boolean")
                        })?;
                    let process = self.process()?;
                    read_only_recovered(|| {
                        construction::page_with_options(
                            process,
                            offset,
                            limit,
                            include_location,
                            include_ui,
                        )
                    })
                } else {
                    // a long list is read whole on every page and the running game rewrites it:
                    // a torn snapshot is read again inside the bounded window, never handed on
                    // (bu161c-f: with ~400 lines one page in seven failed torn_read
                    // and the snapshot list stopped at 0, 128, 256 or 384 lines)
                    let process = self.process()?;
                    read_only_recovered(|| production_lines::page(process, offset, limit))
                }
            }
            "hoi4_research_node_detail" => {
                if object.keys().any(|k| k != "technology_id") {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Unknown node detail argument",
                    ));
                }
                let key = object
                    .get("technology_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "technology_id string required")
                    })?;
                research_ui::validate_detail_key(key)?;
                research_ui::node_detail(self.process()?, key)
            }
            "hoi4_research_nodes" => {
                if object
                    .keys()
                    .any(|k| !["filter", "offset", "limit"].contains(&k.as_str()))
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Unknown current node argument",
                    ));
                }
                let (offset, parsed_limit) = page_bounds(object)?;
                let limit = if object.contains_key("limit") {
                    parsed_limit
                } else {
                    25
                };
                let filter = object
                    .get("filter")
                    .map(|v| {
                        v.as_str().ok_or_else(|| {
                            Error::new("invalid_arguments", "Node filter must be a string")
                        })
                    })
                    .transpose()?;
                if offset > 512
                    || filter.is_some_and(|v| {
                        v.len() > 128 || !v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    })
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Current node query exceeds bounds",
                    ));
                }
                research_ui::nodes_page(self.process()?, offset, limit, filter)
            }
            "hoi4_focus_search_state" => {
                if object
                    .keys()
                    .any(|key| !["focus_id", "include_control"].contains(&key.as_str()))
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Unknown Focus search argument",
                    ));
                }
                let key = object
                    .get("focus_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::new("invalid_arguments", "focus_id string required"))?;
                own_focus::validate_key(key)
                    .map_err(|error| Error::new("invalid_arguments", error.message))?;
                let include_control = match object.get("include_control") {
                    None => false,
                    Some(Value::Bool(value)) => *value,
                    _ => {
                        return Err(Error::new(
                            "invalid_arguments",
                            "include_control must be boolean",
                        ))
                    }
                };
                if include_control {
                    own_focus::search_state_with_control(self.process()?, key)
                } else {
                    own_focus::search_state(self.process()?, key)
                }
            }
            "hoi4_focus_node_detail" | "hoi4_focus_selected_detail" => {
                if !object.contains_key("focus_id")
                    || object
                        .keys()
                        .any(|key| key != "focus_id" && key != "include_geometry")
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Exactly one canonical focus_id required",
                    ));
                }
                let key = object["focus_id"]
                    .as_str()
                    .ok_or_else(|| Error::new("invalid_arguments", "focus_id must be a string"))?;
                own_focus::validate_key(key)?;
                let include_geometry = object
                    .get("include_geometry")
                    .map(|v| {
                        v.as_bool().ok_or_else(|| {
                            Error::new("invalid_arguments", "include_geometry must be boolean")
                        })
                    })
                    .transpose()?
                    .unwrap_or(false);
                if name == "hoi4_focus_selected_detail" {
                    own_focus::selected_detail(self.process()?, key, include_geometry)
                } else {
                    own_focus::node_detail_with_geometry(self.process()?, key, include_geometry)
                }
            }
            "hoi4_focus_list" => {
                if object
                    .keys()
                    .any(|k| !["filter", "offset", "limit"].contains(&k.as_str()))
                {
                    return Err(Error::new("invalid_arguments", "Unknown focus argument"));
                }
                let (offset, limit) = page_bounds(object)?;
                let filter = object
                    .get("filter")
                    .map(|value| {
                        value.as_str().ok_or_else(|| {
                            Error::new("invalid_arguments", "Focus filter must be a string")
                        })
                    })
                    .transpose()?;
                if offset > 4096
                    || filter.is_some_and(|value| {
                        value.len() > 128
                            || !value
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                    })
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Focus query exceeds bounds",
                    ));
                }
                own_focus::snapshot(self.process()?, offset, limit, filter)
            }
            "hoi4_technology_list" => {
                if object.keys().any(|k| {
                    ![
                        "filter",
                        "offset",
                        "limit",
                        "available",
                        "toward",
                        "enabling",
                    ]
                    .contains(&k.as_str())
                }) {
                    return Err(Error::new("invalid_arguments", "Unknown catalog argument"));
                }
                // `available`: only techs not done whose prerequisites (the game's technology
                // files) are all done; w24's executor tried artillery2-5 before artillery1 and each
                // try opened the research tree.
                if object.get("available") == Some(&json!(true)) {
                    let process = self.process()?;
                    let exe = process.identity().map(|i| i.exe.clone()).ok_or_else(|| {
                        Error::new("map_data_unavailable", "Game identity unavailable")
                    })?;
                    let dir = crate::tech_tree::install_dir(&exe).ok_or_else(|| {
                        Error::new("map_data_unavailable", "Technology files not found")
                    })?;
                    let prereqs = crate::tech_tree::prerequisites(&dir)?;
                    let mut done: std::collections::HashSet<String> = Default::default();
                    let mut offset = 0;
                    loop {
                        let page = research::page(process, offset, 100)?;
                        done.extend(
                            page["researched"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|t| t["id"].as_str().map(str::to_string)),
                        );
                        match page["next_offset"].as_u64() {
                            Some(next) if next as usize > offset => offset = next as usize,
                            _ => break,
                        }
                    }
                    let mut all = Vec::new();
                    let mut off = 0;
                    loop {
                        let page = technology::catalog(process, "", off, 100)?;
                        all.extend(
                            page["technologies"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|t| t.as_str().map(str::to_string)),
                        );
                        match page["next_offset"].as_u64() {
                            Some(next) if next as usize > off => off = next as usize,
                            _ => break,
                        }
                    }
                    let metas = crate::tech_tree::metas(&dir).unwrap_or_default();
                    let open: Vec<String> = all
                        .into_iter()
                        .filter(|t| crate::tech_tree::eligible(&prereqs, &metas, &done, t))
                        .collect();
                    let years = crate::tech_tree::years(&dir).unwrap_or_default();
                    let start_years: serde_json::Map<String, Value> = open
                        .iter()
                        .filter_map(|t| years.get(t).map(|y| (t.clone(), json!(y))))
                        .collect();
                    // what each open technology grants and costs, and what leads to the
                    // technologies the caller works toward (both from the files)
                    let all_details = crate::tech_tree::details(&dir).unwrap_or_default();
                    let details: serde_json::Map<String, Value> = open
                        .iter()
                        .filter_map(|t| all_details.get(t).map(|d| (t.clone(), d.clone())))
                        .collect();
                    let toward: serde_json::Map<String, Value> = object
                        .get("toward")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .take(32)
                        .map(|x| {
                            (
                                x.to_string(),
                                json!(crate::tech_tree::toward(&prereqs, &metas, &done, x)),
                            )
                        })
                        .collect();
                    // the parent a sub-technology hangs under: a refusal of one holds its
                    // siblings (the game refused sub-technologies offered as open, live 1936)
                    let parents = crate::tech_tree::sub_parents(&metas);
                    let sub_of: serde_json::Map<String, Value> = open
                        .iter()
                        .filter_map(|t| parents.get(t).map(|p| (t.clone(), json!(p))))
                        .collect();
                    // what unlocks a building (equipment, subunit): the technologies whose files
                    // enable it, whether one is researched, the path to the first; a refused
                    // building whose unlock is not researched waits on that technology
                    let enabling: serde_json::Map<String, Value> = object
                        .get("enabling")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .take(16)
                        .map(|x| {
                            let mut by: Vec<&String> = all_details
                                .iter()
                                .filter(|(_, d)| {
                                    d["enables"]
                                        .as_array()
                                        .is_some_and(|e| e.iter().any(|v| v == x))
                                })
                                .map(|(t, _)| t)
                                .collect();
                            by.sort();
                            let researched = by.iter().any(|t| done.contains(t.as_str()));
                            let path = by
                                .iter()
                                .map(|t| crate::tech_tree::toward(&prereqs, &metas, &done, t))
                                .filter(|p| !p.is_empty())
                                .min_by_key(Vec::len)
                                .unwrap_or_default();
                            (
                                x.to_string(),
                                json!({"by": by, "researched": researched, "toward": path}),
                            )
                        })
                        .collect();
                    return Ok(
                        json!({"technologies": open, "available_only": true, "enabling": enabling,
                        "start_years": start_years, "details": details, "toward": toward, "sub_of": sub_of,
                        "note": "not researched, every path parent and dependency researched, no exclusive partner researched, no scripted allow gate (game files); a DLC-dependent folder may still be inactive"}),
                    );
                }
                let filter = object
                    .get("filter")
                    .map(|v| {
                        v.as_str().ok_or_else(|| {
                            Error::new("invalid_arguments", "Filter must be a string")
                        })
                    })
                    .transpose()?
                    .unwrap_or("");
                let (offset, limit) = page_bounds(object)?;
                if filter.chars().count() > 128 {
                    return Err(Error::new("invalid_arguments", "Filter exceeds bound"));
                }
                technology::catalog(self.process()?, filter, offset, limit)
            }
            "hoi4_wait_for" => {
                if object.keys().any(|k| {
                    ![
                        "timeout_seconds",
                        "until_date",
                        "until_research_ui",
                        "until_assignments",
                    ]
                    .contains(&k.as_str())
                }) {
                    return Err(Error::new("invalid_arguments", "Unknown wait argument"));
                }
                let timeout = if let Some(v) = object.get("timeout_seconds") {
                    v.as_u64()
                        .ok_or_else(|| Error::new("invalid_arguments", "Timeout must be integer"))?
                } else {
                    45
                };
                if !(1..=50).contains(&timeout) {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Timeout must be 1..50 seconds",
                    ));
                }
                if ["until_date", "until_research_ui", "until_assignments"]
                    .iter()
                    .filter(|key| object.contains_key(**key))
                    .count()
                    > 1
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Choose one date, research UI or assignment wait target",
                    ));
                }
                let assignments = object
                    .get("until_assignments")
                    .map(assignment_wait::Target::parse)
                    .transpose()?;
                let ui_target = object
                    .get("until_research_ui")
                    .map(UiTarget::parse)
                    .transpose()?;
                if let Some(target) = ui_target {
                    return self.wait_ui(target, Duration::from_secs(timeout));
                }
                let target = if let Some(v) = object.get("until_date") {
                    // Also "1940.10.01" / "1940-10-01" and {year, month, day}.
                    let converted = match v {
                        Value::String(text) => {
                            let parts: Vec<Value> = text
                                .split(['.', '-', '/'])
                                .filter_map(|p| p.trim().parse::<i64>().ok())
                                .map(Value::from)
                                .collect();
                            Value::Array(parts)
                        }
                        Value::Object(o) => Value::Array(
                            ["year", "month", "day"]
                                .iter()
                                .filter_map(|k| o.get(*k).cloned())
                                .collect(),
                        ),
                        other => other.clone(),
                    };
                    let v = converted.as_array().filter(|a| a.len() == 3).ok_or_else(|| {
                        Error::new(
                            "invalid_arguments",
                            "until_date must be [year, month, day], \"YYYY.MM.DD\" or {year, month, day}",
                        )
                    })?;
                    let numbers: Vec<_> = v
                        .iter()
                        .map(|n| {
                            n.as_i64().ok_or_else(|| {
                                Error::new("invalid_arguments", "Date components must be integers")
                            })
                        })
                        .collect::<Result<_>>()?;
                    Some(calendar::encode(
                        numbers[0],
                        usize::try_from(numbers[1])
                            .map_err(|_| Error::new("invalid_date", "Invalid month"))?,
                        numbers[2],
                    )?)
                } else {
                    None
                };
                worker_wait::wait(
                    commands,
                    Duration::from_secs(timeout),
                    target,
                    assignments,
                    || game::wait_snapshot(self.process()?),
                )
            }
            "hoi4_plan" | "hoi4_plan_run" if commands.and_then(|c| c.plan_path()).is_some() => {
                let commands = commands.unwrap();
                let path = commands.plan_path().unwrap();
                if name == "hoi4_plan" {
                    // request_id / lease_token are ignored like everywhere else.
                    let given = object
                        .keys()
                        .filter(|k| !matches!(k.as_str(), "request_id" | "lease_token"))
                        .count();
                    return match object.get("op").and_then(Value::as_str) {
                        Some("get") if given == 1 => {
                            let mut plan = crate::plan_run::read_plan(&path)?;
                            // A pending date stop reports whether the server can act on it.
                            if plan.get("stop_on_date").is_some_and(|v| !v.is_null()) {
                                if let (Some(status), Some(object)) =
                                    (commands.date_stop_status(), plan.as_object_mut())
                                {
                                    if status["armed"] != json!(true)
                                        && status["fired"] != json!(true)
                                    {
                                        object.insert(
                                            "stop_on_date_unarmed".into(),
                                            json!(status["state"]),
                                        );
                                    }
                                    object.insert("date_stop".into(), status);
                                }
                            }
                            Ok(plan)
                        }
                        Some("set") if given == 2 => {
                            let changes = object
                                .get("plan")
                                .and_then(Value::as_object)
                                .ok_or_else(|| {
                                    Error::new("invalid_arguments", "plan must be an object")
                                })?;
                            crate::plan_run::merge_plan(&path, changes)
                        }
                        // The player asks for a revised plan. The request goes to the change
                        // feed (whoever revises plans reads it there); the plan in force stays.
                        Some("request_revision") if given == 2 => {
                            let reason: String = object
                                .get("reason")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|r| !r.is_empty())
                                .ok_or_else(|| {
                                    Error::new(
                                        "invalid_arguments",
                                        "request_revision needs reason: one line saying what no longer fits",
                                    )
                                })?
                                .chars()
                                .take(300)
                                .collect();
                            crate::watch::feed().note(
                                "revision_requested",
                                false,
                                json!({"reason": reason, "mode": "quick", "by": "player"}),
                            );
                            // continuous planning on (plan key `continuous`, seat 303): the
                            // request goes to the stage writer, which answers with a new stage
                            // merged while the game runs (feed plan_revised or stage_refused)
                            if crate::plan_run::stage_ask(&path, &reason)? {
                                return Ok(json!({"recorded": true, "applied": false, "reason": reason,
                                    "executor_changed": false, "stage_requested": true,
                                    "why_not_applied": "the stage writer answers it in the background; the plan in force runs until then",
                                    "act_now": "to change what the executor does now, change the plan itself with {op:set, plan:{<key>: <value>}}, or give the order with the domain's own tool",
                                    "next": "keep playing the plan in force; the answer arrives as the feed change plan_revised (re-read the goals and plan.brief.md) or stage_refused"}));
                            }
                            // NOT APPLIED, SAID SO (seat 300): a request changes nothing the
                            // executor does until a revised plan arrives; the reply says it in
                            // typed fields and names the means that act now (c13w2:
                            // the player's "hold the 1940.5.10 attack 7 days" was answered
                            // "recorded" and the attack went out on the day, no reviser ran)
                            Ok(json!({"recorded": true, "applied": false, "reason": reason,
                                "executor_changed": false,
                                "why_not_applied": "a revision request is a note for the plan's author: no step of the executor reads it; the plan in force runs unchanged until the feed change plan_revised",
                                "act_now": "to change what the executor does now, change the plan itself with {op:set, plan:{<key>: <value>}} (for example an operation's execute_on or a phase's exit), or give the order with the domain's own tool",
                                "next": "the plan in force stays; keep playing it. A revised plan arrives as the feed change plan_revised"}))
                        }
                        _ => Err(Error::new(
                            "invalid_arguments",
                            "Use {op:get}, {op:set, plan:{...}} or {op:request_revision, reason:\"...\"}",
                        )),
                    };
                }
                if object
                    .keys()
                    .any(|k| !["seconds", "lease_token"].contains(&k.as_str()))
                {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Only seconds and lease_token accepted",
                    ));
                }
                let lease = object
                    .get("lease_token")
                    .and_then(Value::as_str)
                    .ok_or_else(|| Error::new("invalid_arguments", "lease_token required"))?;
                let seconds = object.get("seconds").and_then(Value::as_u64).unwrap_or(60);
                if !(1..=300).contains(&seconds) {
                    return Err(Error::new("invalid_arguments", "seconds must be 1..300"));
                }
                let tools = Internal {
                    server: self,
                    commands,
                };
                let mut guard = PLAN_STATE.lock().unwrap_or_else(|p| p.into_inner());
                let state = guard.get_or_insert_with(Default::default);
                // the executor core, when on, runs on its own thread beside the run (every game hour)
                let body = crate::plan_run::run_with_core(state, &tools, &path, lease, seconds)?;
                // the executor's actions in a run the PLAYER called reach the feed
                // too, as the background step's do (resident::autopilot_step), marked by whom.
                // pr9b 1939.09.07-12: the orders went out in the player's hoi4_plan_run calls,
                // their lines went back only to the player, and the decisions log had no row.
                if !crate::autopilot::autopilot().in_step() {
                    note_player_run_actions(
                        &body,
                        if crate::tick_cadence::in_cadence() {
                            "core_daily_tick"
                        } else {
                            "player_plan_run"
                        },
                    );
                }
                Ok(body)
            }
            // live F19 (w14a/f19_save.json): answer_events:true made the save answer our own news.22 and
            // germany_mefo_bills.1 (plan_run::end_save). A save never answers an event (that is the player's or the
            // plan's event rule's decision): answer_events is accepted for old callers and ignored; the plain save
            // refuses with the open events named (events_open)
            "hoi4_save" if object.contains_key("answer_events") => {
                let plain = save_plain_args(object)?;
                self.call(name, &Value::Object(plain), commands)
            }
            crate::save_edit::TOOL => {
                // a testing tool that writes a marked copy: refused in PLAY, in a campaign and to automation before
                // anything is read (visibility.rs class Test, session_mode.rs COPY_TOOLS)
                let plan = commands.and_then(|c| c.plan_path());
                let dir = plan
                    .as_deref()
                    .and_then(std::path::Path::parent)
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_default();
                crate::session_mode::guard_test_tool(
                    name,
                    &Value::Object(object.clone()),
                    &dir,
                    plan.as_deref(),
                    None,
                )?;
                // the run's own save folder (-userdir RUN/userdata); never a path relative to the server's folder
                if !dir.is_absolute() {
                    return Err(Error::new(
                        "capability_unavailable",
                        "hoi4_save_edit needs an owned run (its save folder RUN/userdata/save games); nothing was written",
                    ));
                }
                crate::save_edit::call_in_run(&dir, object)
            }
            crate::testplan::TOOL => {
                // a testing tool: refused to a playing agent (PLAY) and to automation before anything runs
                // (visibility.rs class Test, session_mode.rs RUNNING_TOOLS)
                let plan = commands.and_then(|c| c.plan_path());
                let dir = plan
                    .as_deref()
                    .and_then(std::path::Path::parent)
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_default();
                crate::session_mode::guard_test_tool(
                    name,
                    &Value::Object(object.clone()),
                    &dir,
                    plan.as_deref(),
                    None,
                )?;
                crate::testplan::call(
                    &TestHost {
                        server: self,
                        commands,
                    },
                    object,
                )
            }
            crate::sim::TOOL => crate::sim::call(
                &TestHost {
                    server: self,
                    commands,
                },
                object,
            ),
            _ if commands.is_some_and(|c| c.supports(name)) => {
                let process = self.process.as_ref().ok_or_else(|| {
                    Error::new("capability_unavailable", "Owned process required for input")
                })?;
                let commands = commands.unwrap();
                // LT-3: a campaign never plays on an edited save (save_edit.rs): every acting tool refuses
                crate::call_ms::part("guards", || -> Result<()> {
                    let kind = crate::session_mode::kind_kept(commands.plan_path().as_deref());
                    if kind != crate::session_mode::Kind::Campaign {
                        return Ok(());
                    }
                    if let Some(dir) = commands
                        .plan_path()
                        .as_deref()
                        .and_then(std::path::Path::parent)
                    {
                        crate::save_edit::refuse_in_campaign(dir)?;
                    }
                    // FAIR guards (fair_guard.rs): the plan runner and direct calls alike, and only in
                    // a campaign (session_mode.rs): a testing session checks no FAIR/META rule.
                    if crate::fair_guard::GUARDED_TOOLS.contains(&name) {
                        let run = crate::fair_guard::run_of(commands.plan_path().as_deref());
                        if run.fair {
                            let facts = commands.fair_facts(process.as_ref());
                            crate::fair_guard::check(name, args, &run, facts.as_deref())?;
                        }
                    }
                    Ok(())
                })?;
                // an interface input with `verify` is proved from the game: each probe's read
                // before and after goes through this server (the visibility rule applies to it), the
                // adapter gets the input without `verify`, the receipt is Verified or Diverged
                if name == "hoi4_ui_act" && args.get("verify").is_some() {
                    let listed = commands.tools();
                    let is_read = |tool: &str| {
                        listed.iter().any(|t| {
                            t["name"] == tool
                                && t["inputSchema"]["properties"].get("lease_token").is_none()
                        })
                    };
                    let read = |tool: &str, a: &Value| self.call(tool, a, Some(commands));
                    let act = |a: &Value| commands.call(process.as_ref(), name, a);
                    return crate::learn::verify::act_verified(args, &is_read, &read, &act);
                }
                // review 1210 finding 6: a skill's steps go through this server, never straight to the adapter
                if name == "hoi4_skill_run" {
                    let step = |tool: &str, a: &Value| self.call(tool, a, Some(commands));
                    return commands
                        .skill_run(process.as_ref(), args, &step)
                        .unwrap_or_else(|| {
                            Err(Error::new(
                                "capability_unavailable",
                                "hoi4_skill_run: this adapter runs no skills",
                            ))
                        });
                }
                // c10 fast reads: a listed read runs on the current image (and its memo); any
                // other call drops the image so the next read is fresh (image_route.rs)
                if crate::image_route::enabled() && crate::image_route::is_image_read(name) {
                    return crate::image_route::read(process.as_ref(), name, args, &|p| {
                        commands.call(p, name, args)
                    });
                }
                crate::image_route::note_call(name);
                commands.call(process.as_ref(), name, args)
            }
            _ => {
                #[cfg(not(target_os = "macos"))]
                if crate::launch::macos::reads::serves(name) {
                    let process = self.process()?;
                    return one_moment(|| crate::launch::macos::reads::call(process, name, args));
                }
                Err(Error::new(
                    "capability_unavailable",
                    "Unknown tool or unsupported arguments; no raw/debug/action fallback",
                ))
            }
        }
    }
    /// `hoi4_state_snapshot`: every recorder read (STATE_READS) through this server, each body
    /// or its error under its key. Only tools listed without a lease parameter are called (the
    /// read lane: they send no input and open no panel); any other is answered not_a_pure_read.
    fn state_snapshot(
        &self,
        args: &serde_json::Map<String, Value>,
        commands: Option<&dyn Commands>,
    ) -> Result<Value> {
        if args.keys().any(|k| k != "since" && k != "skip") {
            return Err(Error::new(
                "invalid_arguments",
                "hoi4_state_snapshot takes since and skip only",
            ));
        }
        let since = match args.get("since") {
            None => 0,
            Some(v) => v.as_u64().ok_or_else(|| {
                Error::new("invalid_arguments", "since must be a non-negative integer")
            })?,
        };
        let skip: Vec<&str> = args
            .get("skip")
            .and_then(Value::as_array)
            .map(|v| v.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let listed = tools(commands);
        let pure: std::collections::HashSet<&str> = listed["tools"]
            .as_array()
            .map(|t| {
                t.iter()
                    .filter(|t| t["inputSchema"]["properties"].get("lease_token").is_none())
                    .filter_map(|t| t["name"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        let began = Instant::now();
        let mut reads = serde_json::Map::new();
        let mut ms = serde_json::Map::new();
        for (key, tool, raw) in STATE_READS {
            if skip.contains(&key) {
                continue;
            }
            if !pure.contains(tool) || tool == "hoi4_state_snapshot" {
                reads.insert(
                    key.into(),
                    json!({"error": Error::new("not_a_pure_read", format!("{tool} is not listed as a lease-free read in this server"))}),
                );
                continue;
            }
            let mut a: Value = serde_json::from_str(raw).unwrap_or_else(|_| json!({}));
            if key == "observe" {
                a["since"] = json!(since);
            }
            let t = Instant::now();
            let body = match self.call(tool, &a, commands) {
                Ok(v) => v,
                Err(e) => json!({ "error": e }),
            };
            ms.insert(
                key.into(),
                json!((t.elapsed().as_secs_f64() * 10000.0).round() / 10.0),
            );
            reads.insert(key.into(), body);
        }
        Ok(json!({"reads": reads, "read_ms": ms,
            "elapsed_ms": (began.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
            "source": "every lease-free read of this server in one pass",
            "input_authorized": false, "observation_paused_game": false}))
    }
    pub fn handle(&self, msg: Value) -> Option<Value> {
        self.handle_with_commands(msg, None)
    }
    /// The launcher knows this is an observation endpoint. Do not query the
    /// process to classify a request before validating its method and arguments.
    pub fn handle_observation(&self, msg: Value) -> Option<Value> {
        let reader =
            matches!(std::env::consts::OS, "windows" | "linux") && !cfg!(feature = "dev-table");
        self.dispatch(msg, None, reader)
    }
    pub fn handle_with_commands(
        &self,
        msg: Value,
        commands: Option<&dyn Commands>,
    ) -> Option<Value> {
        self.dispatch(msg, commands, false)
    }
    fn dispatch(&self, msg: Value, commands: Option<&dyn Commands>, reader: bool) -> Option<Value> {
        let commands = commands.filter(|_| self.process.is_some());
        let os = std::env::consts::OS;
        let id = msg.get("id").cloned();
        let valid = msg.is_object()
            && msg.get("jsonrpc") == Some(&json!("2.0"))
            && msg.get("method").and_then(Value::as_str).is_some();
        if !valid {
            return Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request"}}),
            );
        }
        let method = msg["method"].as_str().unwrap();
        id.as_ref()?;
        let result = match method {
            "initialize" => Ok({
                crate::calendar::set_testing(testing_session(commands));
                resolve_game_calendar(self.process.as_ref().map(|p| p.as_ref() as &dyn Process));

                json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"hoi4-live-native","version":env!("CARGO_PKG_VERSION")}})
            }),
            "ping" => Ok(json!({})),
            "tools/list" if reader => Ok(verified_reads::catalogue(os, tools(None))),
            "tools/list" => Ok(tools(commands)),
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or("");
                if reader && !verified_reads::available(os, name) {
                    let mut v = content(json!({"error":verified_reads::refusal(name, os)}));
                    v["isError"] = json!(true);
                    return Some(json!({"jsonrpc":"2.0","id":id,"result":v}));
                }
                // analytics-1209 patch A: answered by the Python package, no game access; the role from the
                // session (only a testing session may be other than player), never from an argument
                if crate::analytics_bridge::is_analytics(name)
                    && crate::analytics_bridge::tool_list().is_some()
                {
                    let player_only = session_kind(commands) != crate::session_mode::Kind::Testing;
                    let plan = commands.and_then(|c| c.plan_path());
                    let v = crate::analytics_bridge::call(
                        name,
                        msg["params"].get("arguments").unwrap_or(&json!({})),
                        player_only,
                        plan.as_deref().and_then(std::path::Path::parent),
                    );
                    return Some(json!({"jsonrpc":"2.0","id":id,"result":v}));
                }
                let empty = json!({});
                let mut args = msg["params"].get("arguments").unwrap_or(&empty).clone();
                // the executor's own orders never come this way (they call Server::call): a
                // land order from outside on an army a running operation owns is refused, unless
                // the operator overrides it (`operator_override: true`, stripped before the call:
                // a hand order of the live engineer where the executor cannot do what a war
                // needs; logged to stderr)
                let operator = args
                    .as_object_mut()
                    .and_then(|o| o.remove("operator_override"))
                    .is_some_and(|v| v == json!(true));
                if operator {
                    eprintln!("[operator_override] {name} {args}");
                }
                if let Some(why) = (!operator)
                    .then(|| crate::plan_run::operation_guard_outside(name, &mut args))
                    .flatten()
                {
                    let mut v = content(json!({"error": Error::new("owned_by_operation", why)}));
                    v["isError"] = json!(true);
                    return Some(json!({"jsonrpc":"2.0","id":id,"result":v}));
                }
                let args = &args;
                let book = crate::call_ms::begin();
                let answered = if reader && name == "hoi4_capabilities" && args == &json!({}) {
                    Ok(
                        json!({"runtime":"rust","platform":os,"owned_session_bound":self.process.is_some(),
                        "unavailable":self.unavailable,"input_authorized":false,
                        "build":crate::builds::current().map(|b| b.game_version)}),
                    )
                } else if reader && os == "windows" && name == "hoi4_research" && args != &json!({})
                {
                    Err(Error::new(
                        "invalid_arguments",
                        "This reader reports research slots without arguments.",
                    ))
                } else if let Some(e) = self
                    .unavailable
                    .as_ref()
                    .filter(|_| reader && name != "hoi4_session")
                {
                    Err(Error::new(e.code, &e.message))
                } else if reader && name != "hoi4_session" {
                    self.process().and_then(|process| {
                        process.check()?;
                        let value = self.call(name, args, commands)?;
                        process.check()?;
                        verified_reads::project(os, name, value)
                    })
                } else {
                    self.call(name, args, commands)
                };
                let phases = book.finish();
                Ok(with_phases(
                    match answered {
                        Ok(v) => content(v),
                        Err(mut e)
                            if e.code == "invalid_date" && crate::calendar::wants_game_window() =>
                        {
                            // a testing session whose game calendar is not read yet (no initialize
                            // reached it): read it now, the process was used by this call anyway
                            resolve_game_calendar(
                                self.process.as_ref().map(|p| p.as_ref() as &dyn Process),
                            );
                            if !crate::calendar::wants_game_window() {
                                e.message.push_str(
                                "; the loaded game's own calendar is now read (testing session): call again",
                            );
                            }
                            let mut v = content(json!({"error":e}));
                            v["isError"] = json!(true);
                            v
                        }
                        Err(e) => {
                            let mut v = content(json!({"error":e}));
                            v["isError"] = json!(true);
                            v
                        }
                    },
                    phases,
                ))
            }
            _ => Err((-32601, "Method not found")),
        };
        Some(match result {
            Ok(v) => json!({"jsonrpc":"2.0","id":id,"result":v}),
            Err((code, message)) => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
            }
        })
    }
}

/// The actions of a standing-plan run the player called, as `autopilot_action` feed notes with
/// `by: "player_plan_run"`.
fn note_player_run_actions(body: &Value, by: &str) {
    for a in body["actions"].as_array().into_iter().flatten() {
        if let Some(a) = a.as_str() {
            crate::watch::feed().note("autopilot_action", false, json!({"action": a, "by": by}));
        }
    }
}

/// live F19 (pure): hoi4_save's arguments without answer_events (a boolean, ignored: a save never answers an event).
fn save_plain_args(
    object: &serde_json::Map<String, Value>,
) -> Result<serde_json::Map<String, Value>> {
    let mut plain = object.clone();
    match plain.remove("answer_events") {
        None | Some(Value::Bool(_)) => Ok(plain),
        Some(_) => Err(Error::new(
            "invalid_arguments",
            "answer_events must be a boolean",
        )),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_save_never_answers_an_event() {
        // live F19: answer_events:true answered news.22 and germany_mefo_bills.1 inside the save
        let o = json!({"answer_events": true, "request_id": "r", "lease_token": "l"});
        let plain = super::save_plain_args(o.as_object().unwrap()).unwrap();
        assert!(!plain.contains_key("answer_events"));
        assert_eq!(plain.len(), 2);
        let bad = json!({"answer_events": 1});
        assert!(super::save_plain_args(bad.as_object().unwrap()).is_err());
    }

    use super::*;
    use std::cell::Cell;

    #[test]
    fn attached_images_become_mcp_image_items_outside_the_text() {
        let v = content(json!({"file":"x.png",
            crate::screenshot::IMAGES_KEY: [{"type":"image","mimeType":"image/png","data":"AAAA"}]}));
        let items = v["content"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert!(!items[0]["text"].as_str().unwrap().contains("AAAA"));
        assert_eq!(items[1]["type"], "image");
        assert_eq!(
            content(json!({"a":1}))["content"].as_array().unwrap().len(),
            1
        );
    }

    #[test]
    fn state_snapshot_is_a_lease_free_read_of_lease_free_reads() {
        let listing = tools(None);
        let tool = listing["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "hoi4_state_snapshot")
            .unwrap();
        assert!(tool["inputSchema"]["properties"]
            .get("lease_token")
            .is_none());
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        let server = Server {
            process: None,
            unavailable: None,
        };
        let v = server
            .call("hoi4_state_snapshot", &json!({"skip": ["supply"]}), None)
            .unwrap();
        assert_eq!(v["reads"].as_object().unwrap().len(), STATE_READS.len() - 1);
        assert!(v["reads"].get("supply").is_none());
        // no process: each read answers its own error, the snapshot itself still answers
        assert!(v["reads"]["overview"].get("error").is_some());
        assert_eq!(v["input_authorized"], false);
        assert!(server
            .call("hoi4_state_snapshot", &json!({"lease_token": "x"}), None)
            .is_err());
        assert!(server
            .call("hoi4_state_snapshot", &json!({"since": -1}), None)
            .is_err());
    }

    #[test]
    fn the_overview_names_play_as_default_and_each_session_kind() {
        assert_eq!(session_label(crate::session_mode::Kind::Play), "play");
        assert_eq!(session_label(crate::session_mode::Kind::Testing), "testing");
        assert_eq!(
            session_label(crate::session_mode::Kind::Campaign),
            "campaign"
        );
        assert!(!include_str!("game.rs").contains(concat!("\"default_mode\":", "\"testing\"")));
    }

    #[test]
    fn focus_input_probe_is_read_only_and_validates_before_process_access() {
        let server = Server {
            process: None,
            unavailable: None,
        };
        let listing = tools(None);
        let tool = listing["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "hoi4_focus_input_probe")
            .unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        for args in [
            json!({}),
            json!({"focus_id":0}),
            json!({"focus_id":"GER space"}),
            json!({"focus_id":"GER_rhineland","include_pan":1}),
            json!({"focus_id":"GER_rhineland","lease_token":"not allowed"}),
        ] {
            assert_eq!(
                server
                    .call("hoi4_focus_input_probe", &args, None)
                    .unwrap_err()
                    .code,
                "invalid_arguments"
            );
        }
        let error = server
            .call(
                "hoi4_focus_input_probe",
                &json!({"focus_id":"GER_rhineland"}),
                None,
            )
            .unwrap_err();
        #[cfg(not(target_os = "macos"))]
        assert_eq!(error.code, "unsupported_platform");
        #[cfg(target_os = "macos")]
        assert_eq!(error.code, "capability_unavailable");
    }

    #[test]
    fn late_followup_discards_target_and_reports_only_earlier_historical_state() {
        for completed in [Duration::from_secs(1), Duration::from_secs(2)] {
            let start = Instant::now();
            let now = Cell::new(start);
            let mut rejected = 0;
            let prior = fresh_wait_read_with(
                start,
                Duration::from_secs(1),
                &mut rejected,
                || Ok(json!({"date":"earlier_accepted","focus":"unchanged"})),
                || now.get(),
                |_| panic!("Timely initial sample must not sleep"),
            )
            .unwrap();
            let outcome = bounded_wait_read_with(
                start,
                Duration::from_secs(1),
                &mut rejected,
                || {
                    now.set(start + completed);
                    Ok(json!({"date":"late_target","focus":"late_change"}))
                },
                || now.get(),
                |_| panic!("Late success must not sleep or retry"),
            )
            .unwrap();
            let WaitRead::Deadline(refusal) = outcome else {
                panic!("Late value must be discarded");
            };
            let value = historical_wait_timeout(
                prior,
                start,
                start.checked_sub(Duration::from_millis(250)).unwrap(),
                rejected,
                Some(refusal),
            );
            assert_eq!(value["reasons"], json!(["wall_timeout"]));
            assert_eq!(value["state"]["date"], "earlier_accepted");
            assert_eq!(value["state"]["focus"], "unchanged");
            assert_eq!(value["state_historical"], true);
            assert_eq!(value["current_state_verified"], false);
            assert_eq!(value["input_authorized"], false);
            assert!(value["state_age_ms"].as_u64().unwrap() >= 250);
            assert_eq!(
                value["deadline_refusal"]["reason"],
                "snapshot_completed_after_deadline"
            );
            assert_eq!(value["deadline_refusal"]["late_target_accepted"], false);
            assert_eq!(value["deadline_refusal"]["late_scope_accepted"], false);
            assert!(!value.to_string().contains("late_target\""));
        }
    }

    #[test]
    fn late_followup_real_errors_are_never_normalized_into_historical_timeout() {
        for code in [
            "ownership_changed",
            "permission_denied",
            "wait_context_changed",
            "unstable_observation",
        ] {
            let start = Instant::now();
            let now = Cell::new(start);
            let mut rejected = 0;
            let error = bounded_wait_read_with::<Value>(
                start,
                Duration::from_secs(1),
                &mut rejected,
                || {
                    now.set(start + Duration::from_secs(2));
                    Err(Error::new(code, "Real backend refusal"))
                },
                || now.get(),
                |_| panic!("Real error must not sleep or retry"),
            )
            .unwrap_err();
            assert_eq!(error.code, code);
            assert!(error.to_string().contains("Real backend refusal"));
            assert_eq!(rejected, 0);
        }
    }

    #[test]
    fn followup_cross_baseline_scope_is_checked_even_when_payload_completes_late() {
        let before = game::ClockContext {
            playthrough_id: "campaign".into(),
            player: "GER".into(),
            anchors: [1, 2, 3],
            date_raw: 100,
            difficulty: 2,
            historical_raw: 1,
            paused: true,
            speed: 0,
        };
        for field in 0..7 {
            let mut current = before.clone();
            match field {
                0 => current.player = "FRA".into(),
                1 => current.playthrough_id = "different".into(),
                2 => current.anchors[1] = 9,
                3 => current.difficulty = 3,
                4 => current.historical_raw = 0,
                5 => current.date_raw = 99,
                _ => current.date_raw = 101,
            }
            let start = Instant::now();
            let now = Cell::new(start);
            let mut rejected = 0;
            let error = bounded_wait_read_with(
                start,
                Duration::from_secs(1),
                &mut rejected,
                || {
                    now.set(start + Duration::from_secs(2));
                    same_wait_context(&before, &current, if field == 6 { 102 } else { 100 })?;
                    Ok(json!({"target":"not_accepted"}))
                },
                || now.get(),
                |_| panic!("Changed scope must not retry"),
            )
            .unwrap_err();
            assert_eq!(error.code, "wait_context_changed");
        }
    }

    #[test]
    fn late_ui_followup_preserves_changed_anchor_or_slot_error() {
        let before = research_ui::UiContext {
            campaign: game::ClockContext {
                playthrough_id: "campaign".into(),
                player: "GER".into(),
                anchors: [1, 2, 3],
                date_raw: 100,
                difficulty: 2,
                historical_raw: 1,
                paused: true,
                speed: 0,
            },
            anchors: [4, 5, 6, 7, 8, 9],
            slots: vec![10, 11],
        };
        for slot_changed in [false, true] {
            let mut current = before.clone();
            if slot_changed {
                current.slots.swap(0, 1);
            } else {
                current.anchors[5] = 99;
            }
            let start = Instant::now();
            let now = Cell::new(start);
            let mut rejected = 0;
            let error = bounded_wait_read_with(
                start,
                Duration::from_secs(1),
                &mut rejected,
                || {
                    now.set(start + Duration::from_secs(2));
                    same_ui_context(&before, &current, 100)?;
                    Ok(json!({"view":"late_target"}))
                },
                || now.get(),
                |_| panic!("Changed UI scope must not retry"),
            )
            .unwrap_err();
            assert_eq!(error.code, "wait_context_changed");
            assert_eq!(rejected, 0);
        }
    }

    #[test]
    fn followup_torn_deadline_with_prior_state_is_historical_but_initial_remains_strict() {
        let start = Instant::now();
        let now = Cell::new(start);
        let mut rejected = 0;
        let outcome = bounded_wait_read_with::<Value>(
            start,
            Duration::from_secs(1),
            &mut rejected,
            || {
                now.set(start + Duration::from_secs(1));
                Err(Error::new("torn_read", "Changed fields"))
            },
            || now.get(),
            |_| panic!("Expired torn read must not sleep"),
        )
        .unwrap();
        let WaitRead::Deadline(refusal) = outcome else {
            panic!("No timely sample exists");
        };
        let value = historical_wait_timeout(
            json!({"accepted":"prior"}),
            start,
            start,
            rejected,
            Some(refusal),
        );
        assert_eq!(value["reasons"], json!(["wall_timeout"]));
        assert_eq!(value["state_historical"], true);
        assert_eq!(value["rejected_torn_reads"], 1);
        assert_eq!(
            value["deadline_refusal"]["reason"],
            "no_stable_snapshot_before_deadline"
        );
        now.set(start);
        let error = fresh_wait_read_with::<Value>(
            start,
            Duration::from_secs(1),
            &mut rejected,
            || {
                now.set(start + Duration::from_secs(1));
                Err(Error::new("torn_read", "No initial sample"))
            },
            || now.get(),
            |_| panic!("No initial stable sample must not retry late"),
        )
        .unwrap_err();
        assert_eq!(error.code, "unstable_observation");
    }

    #[test]
    fn followup_timely_sample_and_already_expired_boundary_stay_distinct() {
        let start = Instant::now();
        let now = Cell::new(start);
        let mut rejected = 0;
        let outcome = bounded_wait_read_with(
            start,
            Duration::from_secs(1),
            &mut rejected,
            || {
                now.set(start + Duration::from_millis(999));
                Ok(json!({"sample":"timely"}))
            },
            || now.get(),
            |_| panic!("Timely read must not sleep"),
        )
        .unwrap();
        let WaitRead::Fresh(value) = outcome else {
            panic!("Timely sample must remain fresh");
        };
        assert_eq!(value["sample"], "timely");
        now.set(start + Duration::from_secs(1));
        let outcome = bounded_wait_read_with::<Value>(
            start,
            Duration::from_secs(1),
            &mut rejected,
            || panic!("Already expired followup must not start any read"),
            || now.get(),
            |_| panic!("Already expired followup must not sleep"),
        )
        .unwrap();
        let WaitRead::Deadline(refusal) = outcome else {
            panic!("Expired followup has no payload");
        };
        assert_eq!(refusal.reason(), "deadline_before_read");
    }

    #[test]
    fn wait_refuses_a_successful_read_completed_at_or_after_its_deadline() {
        for late in [Duration::from_secs(1), Duration::from_secs(2)] {
            let start = Instant::now();
            let now = Cell::new(start);
            let reads = Cell::new(0);
            let mut rejected = 0;
            let error = fresh_wait_read_with(
                start,
                Duration::from_secs(1),
                &mut rejected,
                || {
                    reads.set(reads.get() + 1);
                    now.set(start + late);
                    Ok(json!({"date":"target_reached_too_late"}))
                },
                || now.get(),
                |_| panic!("A late successful read must not retry or sleep"),
            )
            .unwrap_err();
            assert_eq!(error.code, "unstable_observation");
            assert_eq!(reads.get(), 1);
            assert_eq!(rejected, 0);
        }
    }

    #[test]
    fn a_torn_moment_is_read_again_four_times_and_any_other_error_is_final() {
        let run = |torn: usize, code: &'static str| {
            let mut reads = 0;
            let answer = one_moment(|| {
                reads += 1;
                if reads <= torn {
                    Err(Error::new(code, "x"))
                } else {
                    Ok(reads)
                }
            });
            (answer.map_err(|e| e.code), reads)
        };
        assert_eq!(run(2, "torn_read"), (Ok(3), 3));
        assert_eq!(run(9, "torn_read"), (Err("torn_read"), 4));
        assert_eq!(run(1, "invalid_array"), (Err("invalid_array"), 1));
    }
    #[test]
    fn wait_torn_retry_retains_original_budget_and_caps_its_sleep() {
        let start = Instant::now();
        let now = Cell::new(start);
        let reads = Cell::new(0);
        let slept = Cell::new(Duration::ZERO);
        let mut rejected = 0;
        let error = fresh_wait_read_with::<Value>(
            start,
            Duration::from_millis(300),
            &mut rejected,
            || {
                reads.set(reads.get() + 1);
                now.set(start + Duration::from_millis(280));
                Err(Error::new("torn_read", "Own clock changed"))
            },
            || now.get(),
            |delay| {
                slept.set(slept.get() + delay);
                now.set(now.get() + delay);
            },
        )
        .unwrap_err();
        assert_eq!(error.code, "unstable_observation");
        assert_eq!(reads.get(), 1);
        assert_eq!(rejected, 1);
        assert_eq!(slept.get(), Duration::from_millis(20));
    }

    #[test]
    fn wait_accepts_only_a_timely_fresh_sample_after_a_torn_retry() {
        let start = Instant::now();
        let now = Cell::new(start);
        let reads = Cell::new(0);
        let mut rejected = 0;
        let value = fresh_wait_read_with(
            start,
            Duration::from_secs(1),
            &mut rejected,
            || {
                reads.set(reads.get() + 1);
                now.set(now.get() + Duration::from_millis(100));
                if reads.get() == 1 {
                    Err(Error::new("torn_read", "Own clock changed"))
                } else {
                    Ok(json!({"date":"fresh_timely_target"}))
                }
            },
            || now.get(),
            |delay| now.set(now.get() + delay),
        )
        .unwrap();
        assert_eq!(value["date"], "fresh_timely_target");
        assert_eq!(reads.get(), 2);
        assert_eq!(rejected, 1);
        assert_eq!(now.get() - start, Duration::from_millis(450));
    }

    #[test]
    fn wait_preserves_a_late_identity_error_without_retry_or_cached_success() {
        let start = Instant::now();
        let now = Cell::new(start);
        let reads = Cell::new(0);
        let mut rejected = 0;
        let error = fresh_wait_read_with::<Value>(
            start,
            Duration::from_secs(1),
            &mut rejected,
            || {
                reads.set(reads.get() + 1);
                now.set(start + Duration::from_secs(2));
                Err(Error::new("ownership_changed", "Own process was replaced"))
            },
            || now.get(),
            |_| panic!("Identity errors must not sleep or retry"),
        )
        .unwrap_err();
        assert_eq!(error.code, "ownership_changed");
        assert_eq!(reads.get(), 1);
        assert_eq!(rejected, 0);
    }

    #[test]
    fn wait_retries_torn_reads_and_only_returns_a_fresh_snapshot() {
        let mut calls = 0;
        let mut rejected = 0;
        let result = fresh_wait_read(
            Instant::now(),
            Duration::from_secs(2),
            &mut rejected,
            || {
                calls += 1;
                if calls == 1 {
                    Err(Error::new("torn_read", "Fixture clock advanced"))
                } else {
                    Ok(json!({"date":"fresh"}))
                }
            },
        )
        .unwrap();
        assert_eq!(result["date"], "fresh");
        assert_eq!(calls, 2);
        assert_eq!(rejected, 1);
    }
    #[test]
    fn wait_deadline_never_returns_a_prior_snapshot_and_identity_errors_are_not_retried() {
        let mut rejected = 0;
        let mut calls = 0;
        let error = fresh_wait_read::<Value, _>(
            Instant::now(),
            Duration::from_millis(1),
            &mut rejected,
            || {
                calls += 1;
                if calls == 1 {
                    Err(Error::new("torn_read", "Fixture first sample torn"))
                } else {
                    Ok(json!({"date":"too late"}))
                }
            },
        )
        .unwrap_err();
        assert_eq!(error.code, "unstable_observation");
        // Scheduling can consume the entire 1 ms before the first callback.
        // Both paths must refuse the late fresh sample, with no second read.
        assert!(calls <= 1);
        assert_eq!(rejected, calls);
        let rejected_before = rejected;
        let error = fresh_wait_read::<Value, _>(
            Instant::now().checked_sub(Duration::from_secs(2)).unwrap(),
            Duration::from_secs(1),
            &mut rejected,
            || panic!("Already expired deadline must never invoke a read"),
        )
        .unwrap_err();
        assert_eq!(error.code, "unstable_observation");
        assert_eq!(rejected, rejected_before);
        let mut calls = 0;
        let error = fresh_wait_read::<Value, _>(
            Instant::now(),
            Duration::from_secs(60),
            &mut rejected,
            || {
                calls += 1;
                Err(Error::new("ownership_changed", "Fixture replacement"))
            },
        )
        .unwrap_err();
        assert_eq!(error.code, "ownership_changed");
        assert_eq!(calls, 1);
        assert_eq!(rejected, rejected_before);
    }
    #[test]
    fn wait_binds_context_and_monotonic_date_but_allows_ordinary_clock_changes() {
        let before = game::ClockContext {
            playthrough_id: "campaign".into(),
            player: "GER".into(),
            anchors: [1, 2, 3],
            date_raw: 100,
            difficulty: 2,
            historical_raw: 1,
            paused: true,
            speed: 0,
        };
        let mut current = before.clone();
        current.date_raw = 101;
        current.paused = false;
        current.speed = 4;
        assert!(same_wait_context(&before, &current, 100).is_ok());
        for field in 0..6 {
            let mut changed = current.clone();
            match field {
                0 => changed.player = "FRA".into(),
                1 => changed.playthrough_id = "other".into(),
                2 => changed.anchors[1] = 9,
                3 => changed.difficulty = 3,
                4 => changed.historical_raw = 0,
                _ => changed.date_raw = 99,
            }
            assert_eq!(
                same_wait_context(&before, &changed, 100).unwrap_err().code,
                "wait_context_changed"
            );
        }
        assert_eq!(
            same_wait_context(&before, &current, 102).unwrap_err().code,
            "wait_context_changed"
        );
    }

    #[test]
    fn read_only_tools_replace_only_whole_torn_snapshots_and_report_them() {
        use std::cell::Cell;
        let calls = Cell::new(0);
        let value = read_only_recovered(|| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                Err(Error::new(
                    "torn_read",
                    "Snapshot witness changed; section=opener",
                ))
            } else {
                Ok(json!({"ok":true}))
            }
        })
        .unwrap();
        assert_eq!(calls.get(), 2);
        assert_eq!(value["ok"], true);
        let discarded = value["discarded_torn_snapshots"].as_array().unwrap();
        assert_eq!(discarded.len(), 1);
        assert_eq!(discarded[0]["phase"], "read_only");
        assert_eq!(discarded[0]["input_authorized"], false);
        let calls = Cell::new(0);
        let error = read_only_recovered(|| {
            calls.set(calls.get() + 1);
            Err(Error::new("invalid_construction", "type differs"))
        })
        .unwrap_err();
        assert_eq!((calls.get(), error.code), (1, "invalid_construction"));
        let calls = Cell::new(0);
        let error = read_only_recovered(|| {
            calls.set(calls.get() + 1);
            Err(Error::new("torn_read", "always"))
        })
        .unwrap_err();
        assert_eq!((calls.get(), error.code), (4, "torn_read"));
        assert!(error.message.contains("discarded_preinput_reads"));
    }
}
