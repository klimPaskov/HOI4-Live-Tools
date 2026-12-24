//! Ordinary input for one owned macOS game: exclusive lease, durable
//! journals, CGEvent keys and clicks only while the owned window is front-most,
//! and fresh memory readback for every step. The clock keeps the Linux tool
//! contract; research starts are driven by live GUI geometry.
// Windows has no input backend yet, so nothing binds the management tools there: this code is
// compiled and unit-tested on Windows but not reachable (docs/dev/PORTING_STATUS.md).
#![cfg_attr(windows, allow(dead_code))]
mod action_fence;
mod agency_act;
mod air;
mod airact;
mod airattach;
mod aircover;
mod airread;
mod airui;
mod alerts;
mod answer_samples;
mod armies;
mod army_hq;
mod army_roles;
mod bop;
mod command_limit;
mod commanders;
mod construction;
mod construction_find;
mod defines_read;
mod fair_facts;
// Linux and Windows only: beside this folder, whose files are all read at macOS addresses.
#[cfg(not(target_os = "macos"))]
#[path = "script_flags.rs"]
mod flags;
pub mod hour_ring;
mod inproc;
mod inproc_armies;
mod inproc_bundle;
mod inproc_capture;
mod inproc_cfocus;
mod inproc_construction;
mod inproc_decisions;
mod inproc_decrypt;
mod inproc_diplomacy;
mod inproc_doctrine;
mod inproc_events;
mod inproc_exercise;
mod inproc_faction;
mod inproc_faction2;
mod inproc_holds;
mod inproc_intel;
mod inproc_mio;
mod inproc_moves;
mod inproc_navy;
mod inproc_orders;
mod inproc_picks;
mod inproc_politics;
mod inproc_projects;
mod inproc_research;
mod inproc_session;
mod inproc_training;
mod inproc_units;
mod legibility_tool;
mod membership_judge;
mod navaldom;
mod operation_act;
mod paradrop;
mod plan_judge;
mod popup;
mod railway;
mod reach;
mod readback;
#[cfg(not(target_os = "macos"))]
pub(crate) mod reads;
mod straits;
pub use answer_samples::{answer_sample, ANSWER_SAMPLES};
mod volunteers;
// Internal prospective click opener; no tool/configuration registration.
mod construction_find_open;
// Default-off single ordinary Escape qualification.
mod construction_cancel;
mod construction_open;
// Default-off one-action qualification; full campaign acceptance remains false.
mod abilities;
mod camera;
mod clock_lane;
mod construction_place;
mod construction_select;
mod controller_epoch;
mod country_status;
mod daily;
mod daynight;
mod decisions;
mod deployment;
mod design_edit;
mod design_ui;
mod designer;
mod designs;
mod diplomacy;
mod diplomacy_keys;
mod diplomacy_state;
mod division_xp;
mod doctrine_act;
mod doctrines;
mod event_options;
mod events;
mod faction;
mod fleetmem;
mod fleetops;
mod order_lane;
mod raids;
mod typed;

mod landspec;

mod navair;
mod weather;
// The input probe is used by the macOS main loop only.
#[cfg_attr(target_os = "linux", allow(dead_code, unused_imports))]
mod focus;
mod front_plan;
mod glide;
mod occlaw;
mod peace;
mod surrender;
mod trade;
#[cfg(target_os = "macos")]
pub(crate) use focus::input_probe as focus_input_probe;
mod battle_ends;
mod battles;
mod economy_detail;
mod input_gate;
mod intel_live;
mod intelligence;
mod invasion;
mod invasion_gates;
mod journal;
mod kit;
mod leader_act;
mod learn_tools;
#[cfg(test)]
mod live_designer;
#[cfg(test)]
mod live_designs;
#[cfg(test)]
mod live_reads;
#[cfg(test)]
mod live_reads_mgmt;
#[cfg(test)]
mod live_reads_navalair;
mod loc;
mod mapdata;
mod mapmode;
mod maptarget;
#[cfg(target_os = "macos")]
pub mod menu;
mod menu_guard;
mod mgmt;
mod mio_act;
mod mios;
mod modlayer;
mod naval;
mod navalact;
mod navalui;
mod occupation;
mod officer_state;
mod panelkit;
mod pockets;
mod politics;
mod production;
mod research;
mod research_extras;
mod resources;
mod screenmap;
mod settle;
mod special_project_rules;
mod special_projects;
pub mod start_probe;
mod state_table;
mod states;
mod stateslots;
mod stockpile;
mod supply;
mod supplymem;
mod template_edit;
mod template_get;
mod terrain;
#[cfg(test)]
mod testmem;
mod ui;
mod ui_action;
mod units;
mod war_stats;
mod wars;
mod winroute;
use crate::{
    actions::{Action, Backend, Epoch, Journal, State},
    error::{Error, Result},
    game,
    input_lease::InputAuthority,
    platform::{
        game_input::{GameInput, Key},
        Process,
    },
    protocol::Commands,
    script,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    controller: String,
    player: String,
    #[serde(default)]
    daily_research: bool,
    #[serde(default)]
    daily_production: bool,
    #[serde(default)]
    daily_focus: bool,
    /// Qualification only: the ordinary T opener is not campaign accepted.
    #[serde(default)]
    construction_panel: bool,
    /// Qualification only: ordinary template selection does not place a building.
    #[serde(default)]
    construction_selection: bool,
    /// Qualification only: type a state ID into an already-open Find view.
    #[serde(default)]
    construction_navigation: bool,
    /// Qualification only: one exact selected template at the calibrated center.
    #[serde(default)]
    construction_placement: bool,
    #[serde(default)]
    placement_deadline_epoch: Option<f64>,
    /// Qualification only: one original ordinary Escape; no worker integration.
    #[serde(default)]
    construction_cancellation: bool,
    #[serde(default)]
    cancellation_deadline_epoch: Option<f64>,
    /// Qualification only: one ordinary named Find button click; no worker.
    #[serde(default)]
    construction_find_open: bool,
    #[serde(default)]
    find_open_deadline_epoch: Option<f64>,
}

// Convert the caller's absolute qualification bound once;
// never renew it on a lease, request, retry or delayed server response.
fn qualification_remaining(
    enabled: bool,
    epoch: Option<f64>,
    now: f64,
) -> Result<Option<Duration>> {
    if !enabled {
        return Ok(None);
    }
    let end = epoch.ok_or_else(|| {
        Error::new(
            "invalid_input_binding",
            "Action needs its immutable qualification deadline",
        )
    })?;
    let remaining = end - now;
    if !now.is_finite()
        || !end.is_finite()
        || !remaining.is_finite()
        || remaining <= 0.
        || remaining > 180.
    {
        return Err(Error::new(
            "invalid_input_binding",
            "Original qualification deadline must be within 180 seconds",
        ));
    }
    Ok(Some(Duration::from_secs_f64(remaining)))
}
fn nonce() -> Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

struct Guard {
    epoch: Epoch,
    anchors: [u64; 3],
    playthrough: String,
    latest_date: i32,
    persisted: controller_epoch::ControllerEpoch,
    poisoned: bool,
    /// live A8: the tag a test-mode console `tag` command switches to; the next observation that reads it moves the
    /// epoch there (instead of quarantining the controller as another campaign)
    follow: Option<String>,
    /// c10, TESTS ONLY: the run is a testing session, so an in-session save load moves the controller to the loaded
    /// game (`rebase_after_load`) instead of quarantining it
    testing: bool,
    /// the epoch before the last load-rebase: the lease held under it follows to the new one (InputAuthority)
    rebased_from: Option<Epoch>,
}
impl Guard {
    /// Fresh own clock state; refuses another game, campaign or a rewound date.
    fn observe(&mut self, process: &dyn Process) -> Result<State> {
        let context = self.observe_context(process)?;
        Ok(State {
            epoch: self.epoch.clone(),
            paused: context.paused,
            speed: context.speed,
        })
    }
    fn observe_context(&mut self, process: &dyn Process) -> Result<game::ClockContext> {
        if self.poisoned || self.persisted.blocked() {
            return Err(Error::new(
                "action_uncertain",
                "Controller identity is quarantined",
            ));
        }
        if process.identity() != Some(&self.epoch.game) {
            self.poisoned = true;
            return Err(Error::new("ownership_changed", "Clock process differs"));
        }
        let mut retries = 0;
        let context = loop {
            match game::clock_context(process) {
                Err(e) if e.code == "torn_read" && retries < 3 => {
                    retries += 1;
                    crate::phase::sleep(Duration::from_millis(2));
                }
                result => break result?,
            }
        };
        if self.testing {
            let game = self.epoch.game.clone();
            if let Some(next) = self
                .persisted
                .rebase_after_load(&game, &context, &nonce()?)?
            {
                self.rebased_from.get_or_insert_with(|| self.epoch.clone());
                self.epoch = next;
                self.anchors = context.anchors;
                self.playthrough = context.playthrough_id.clone();
                self.latest_date = context.date_raw;
                self.follow = None;
            }
        }
        if self.follow.as_deref() == Some(context.player.as_str())
            && context.player != self.epoch.player
        {
            self.epoch = self.persisted.follow_player(&context)?;
            self.follow = None;
        }
        // Persisted validation is sticky, including a later restored context.
        self.persisted.observe(&self.epoch, &context)?;
        if context.anchors != self.anchors
            || context.playthrough_id != self.playthrough
            || context.player != self.epoch.player
            || context.date_raw < self.latest_date
        {
            self.poisoned = true;
            return Err(Error::new(
                "ownership_changed",
                "Campaign context changed; a fresh owned run is required",
            ));
        }
        self.latest_date = context.date_raw;
        Ok(context)
    }
}

struct Control {
    guard: Guard,
    authority: InputAuthority,
    /// the clock journal, shared with the module's clock lane (clock_lane.rs), which never takes `Control`;
    /// locked after `Control` here, alone there
    journal: Arc<Mutex<Journal>>,
    actions: journal::GameJournal,
}

/// `Control` held by a call; when it is let go, the lease and the campaign identity are copied for the clock lane.
struct Held<'a> {
    control: crate::controller_queue::Controlled<'a, Control>,
    mirror: &'a Mutex<Option<clock_lane::Mirror>>,
}
impl std::ops::Deref for Held<'_> {
    type Target = Control;
    fn deref(&self) -> &Control {
        &self.control
    }
}
impl std::ops::DerefMut for Held<'_> {
    fn deref_mut(&mut self) -> &mut Control {
        &mut self.control
    }
}
impl Drop for Held<'_> {
    fn drop(&mut self) {
        let copy = clock_lane::Mirror::of(&self.control.guard, self.control.authority.view());
        if let Ok(mut m) = self.mirror.lock() {
            *m = Some(copy);
        }
    }
}

pub struct MacClock {
    construction_panel: bool,
    construction_selection: bool,
    construction_navigation: bool,
    construction_placement: bool,
    placement_until: Option<Instant>,
    construction_cancellation: bool,
    cancellation_until: Option<Instant>,
    construction_find_open: bool,
    find_open_until: Option<Instant>,
    directory: std::path::PathBuf,
    daily: daily::Controller,
    keys: Arc<dyn GameInput>,
    /// The pause watch on `keys`; every input lane brackets its actions with it.
    pause: Arc<crate::pause_guard::Watch>,
    state: Arc<Mutex<Control>>,
    /// the queue at `state`: an input order waits there by priority until its deadline (crate::controller_queue)
    gate: crate::controller_queue::Gate,
    /// the second Control: a clock write the module serves runs beside `state`, never behind it (clock_lane.rs)
    lane: clock_lane::Lane,
    /// The game journal's receipts outside `state` (a handle on the same journal with its own short lock): verdict
    /// looks and request-id checks never wait on an input tool's UI run, which holds `state` for its whole run.
    receipts: journal::GameJournal,
    process: Arc<dyn Process + Send + Sync>,
}
/// Where the game writes its saves: the run's own user folder for a game this runtime launched
/// (`-userdir` RUN/userdata), the game's user folder for a game the user started and the runtime
/// attached to (its `-userdir` argument, else Documents/Paradox Interactive/Hearts of Iron IV).
fn save_folder(directory: &Path) -> std::path::PathBuf {
    let own = directory.join("userdata").join("save games");
    let session = std::fs::read(directory.join("session.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let Some(session) = session.filter(|s| s["attached"] == json!(true)) else {
        return own;
    };
    session["game"]["exe"]
        .as_str()
        .and_then(modlayer::userdir)
        .map(|d| d.join("save games"))
        .filter(|d| d.is_dir())
        .unwrap_or(own)
}
/// The game's user folder (logs, saves): the parent of the save folder.
fn user_folder(directory: &Path) -> std::path::PathBuf {
    let saves = save_folder(directory);
    saves.parent().map_or(saves.clone(), Path::to_path_buf)
}
impl MacClock {
    /// The testing tools (session_mode.rs, test_tools.rs). hoi4_logs is a pure file read; the
    /// console tools are leased input through the ordinary journal, refused inside automation and
    /// marked in a campaign before any key.
    fn test_tool(
        &self,
        process: &dyn Process,
        name: &str,
        args: &serde_json::Map<String, Value>,
    ) -> Result<Value> {
        let logs = crate::game_logs::logs_dir(&user_folder(&self.directory));
        let plan = self.plan_path();
        if name == crate::screenshot::TOOL {
            // a pure read: a capture of the owned window, no lease, no input, never a mark
            let request = crate::screenshot::request(args)?;
            crate::session_mode::guard_test_tool(
                name,
                &Value::Object(args.clone()),
                &self.directory,
                plan.as_deref(),
                None,
            )?;
            const GAME: (u32, u32) = (1920, 1080);
            let image = crate::screenshot::Rgb::from_capture(&self.keys.capture(GAME)?, GAME)?;
            return crate::screenshot::take(&image, &request, &self.directory);
        }
        if name == crate::test_tools::PLAN_PROBE {
            // round 22 (F47): the attach fields of the named groups' orders, read only; macOS 1.20.x offsets
            allowed(args, &["groups"])?;
            let mark = crate::session_mode::guard_test_tool(
                name,
                &Value::Object(args.clone()),
                &self.directory,
                plan.as_deref(),
                None,
            )?;
            let groups: Vec<String> = args
                .get("groups")
                .and_then(Value::as_array)
                .filter(|l| (1..=12).contains(&l.len()))
                .map(|l| {
                    l.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "groups: 1..12 army or army group names",
                    )
                })?;
            // the macOS layout only (fld refuses these keys on the Linux and Windows tables); every order is checked by
            // its exact vtable first, so another layout fails closed
            let rows: Vec<Value> = groups
                .iter()
                .map(|g| {
                    ui::read(process, |r, i| armies::plan_probe(r, i, g))
                        .unwrap_or_else(|e| json!({"group": g, "error": e}))
                })
                .collect();
            let mut out = json!({"groups": rows,
                "offsets": {"attach_byte": "0x269", "attach_ids": "0x270/0x27c", "group": "0x38", "split": "0x340",
                    "front_section": "0x230", "source": "1.20.1 binary read (0x100903760, 0x10093ac30)"}});
            if let Some(m) = mark {
                out["mark"] = m;
            }
            return Ok(out);
        }
        if name == crate::test_tools::LOGS_TOOL {
            allowed(args, &["log", "since", "grep", "limit", "tail", "set_mark"])?;
            crate::session_mode::guard_test_tool(
                name,
                &Value::Object(args.clone()),
                &self.directory,
                plan.as_deref(),
                None,
            )?;
            if let Some(m) = args.get("set_mark").and_then(Value::as_str) {
                let offsets = crate::game_logs::mark(&self.directory, &logs, m)?;
                return Ok(json!({"mark": m, "offsets": offsets}));
            }
            let log = args.get("log").and_then(Value::as_str).unwrap_or("error");
            if let Some(n) = args.get("tail").and_then(Value::as_u64) {
                return crate::game_logs::tail(&logs, log, n.clamp(1, 2000) as usize);
            }
            let since = args
                .get("since")
                .and_then(Value::as_str)
                .unwrap_or("session");
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(100)
                .clamp(1, 2000) as usize;
            return crate::game_logs::delta(
                &self.directory,
                &logs,
                log,
                since,
                args.get("grep").and_then(Value::as_str),
                limit,
            );
        }
        allowed(
            args,
            &[
                "commands",
                "effect",
                "scope",
                "event",
                "tag",
                "wait_s",
                "toggle_key_code",
                "trigger",
                "keep_open",
                "blind",
                "request_id",
                "lease_token",
            ],
        )?;
        let commands = crate::test_tools::commands(name, args)?;
        let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
        let (keep_open, blind) = (flag("keep_open"), flag("blind"));
        let run = self.directory.clone();
        let toggle = crate::test_tools::toggle_code(args)?;
        let id = string(args, "request_id")?.to_string();
        let token = string(args, "lease_token")?.to_string();
        // the plain date text (1936.01.01.12), never the date object encoded as a string
        let date = crate::game::snapshot(process).ok().and_then(|v| {
            v["date"]["text"]
                .as_str()
                .or_else(|| v["date"].as_str())
                .map(str::to_string)
        });
        let mark = crate::session_mode::guard_test_tool(
            name,
            &Value::Object(args.clone()),
            &self.directory,
            plan.as_deref(),
            date.clone(),
        )?;
        let log_mark = crate::test_tools::mark_name(name);
        crate::game_logs::mark(&self.directory, &logs, log_mark)?;
        let typed = {
            let mut state = self.hold()?;
            input_gate::check_in(
                &*lock_journal(&state.journal)?,
                &state.actions,
                &state.guard.epoch.game,
                false,
                Some(&id),
                journal::domain_of(name),
            )?;
            let Control {
                guard,
                authority,
                actions,
                ..
            } = &mut *state;
            // live A8 (w14a): `tag POL` switched the country, the answer was action_unconfirmed and the next
            // switch was refused invalid_controller_epoch: the epoch and the lease follow a test-mode switch
            let switch = crate::test_tools::switch_target(&commands);
            let old_epoch = guard.epoch.clone();
            guard.follow = switch.clone();
            let job = ui_action::Job {
                kind: "console",
                action: json!({"kind": "console", "tool": name, "commands": commands}),
                plan: Box::new(|_| Ok(())),
                dispatch: Box::new(|_, keys| {
                    // nothing typed yet: the console state was unreadable or it did not open
                    crate::test_tools::type_commands(
                        keys, toggle, &commands, &run, keep_open, blind,
                    )
                    .map_err(|e| match e.code {
                        "console_state_unreadable" | "console_not_open" => {
                            ui_action::Fail::Refused(e)
                        }
                        _ => e.into(),
                    })
                }),
                settle: Box::new(|_, seen| {
                    Ok(match seen {
                        Some(v) => journal::Outcome::Reached(v.clone()),
                        None => journal::Outcome::Unobservable,
                    })
                }),
            };
            let ran = ui_action::run_bounded(
                job,
                // 4 s a command plus 0.1 s a typed character (long trigger checks)
                30 + 4 * commands.len() as u64
                    + commands.iter().map(|c| c.len() as u64).sum::<u64>() / 10,
                &id,
                &token,
                self.process.as_ref(),
                &*self.keys,
                guard,
                authority,
                actions,
            );
            match switch {
                None => ran?,
                Some(tag) => {
                    // the readback: the player read from the game after the switch
                    let seen = guard.observe(process).map(|s| s.epoch.player);
                    guard.follow = None;
                    match seen {
                        Ok(player) if player == tag => {
                            if guard.epoch != old_epoch {
                                authority.follow_epoch(&token, &old_epoch, guard.epoch.clone())?;
                            }
                            json!({"switched": {"to": tag, "player_read": player, "from": old_epoch.player},
                                   "console": ran.ok()})
                        }
                        Ok(player) => {
                            return Err(Error::new(
                                "action_diverged",
                                format!(
                                    "tag {tag}: the game's player reads {player} after the command"
                                ),
                            ))
                        }
                        Err(e) => return Err(ran.err().unwrap_or(e)),
                    }
                }
            }
        };
        let mut out =
            json!({"tool": name, "commands": commands, "game_date": date, "result": typed});
        if name == "hoi4_eval_effect" && commands.iter().any(|c| c.contains("_0 TRUE\"")) {
            // the effect's own log line in game.log: text proof that the line ran
            let tag = crate::test_tools::check_tag(&id);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
            let ran = loop {
                let lines: Vec<String> = crate::game_logs::delta(
                    &self.directory,
                    &logs,
                    "game",
                    log_mark,
                    Some(&tag),
                    50,
                )
                .ok()
                .and_then(|v| v["lines"].as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|l| l["line"].as_str().map(str::to_string))
                .collect();
                if crate::test_tools::check_answers(&lines, &tag).contains_key(&0) {
                    break true;
                }
                if std::time::Instant::now() >= deadline {
                    break false;
                }
                crate::phase::sleep(std::time::Duration::from_millis(400));
            };
            out["reply_text"] = json!({"ran": ran, "tag": tag, "how": if ran { "the effect line ran: its log effect wrote the tag to game.log" } else { "no tag in game.log: the line did not run (see logs.error_log and the reply image)" }});
        }
        if name == crate::test_tools::CHECK_TRIGGER {
            // the answers are the `log` effect's lines in game.log, tagged by this request id
            let tag = crate::test_tools::check_tag(&id);
            let plan = crate::test_tools::check_plan(
                args.get("trigger").and_then(Value::as_str).unwrap_or(""),
                args.get("scope").and_then(Value::as_str),
                &tag,
            )?;
            let asked = plan.iter().filter(|c| c.command.is_some()).count();
            let wait = args
                .get("wait_s")
                .and_then(Value::as_f64)
                .unwrap_or(6.0)
                .clamp(0.0, 20.0);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs_f64(wait);
            let answers = loop {
                let lines: Vec<String> = crate::game_logs::delta(
                    &self.directory,
                    &logs,
                    "game",
                    log_mark,
                    Some(&tag),
                    2000,
                )
                .ok()
                .and_then(|v| v["lines"].as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|l| l["line"].as_str().map(str::to_string))
                .collect();
                let got = crate::test_tools::check_answers(&lines, &tag);
                if got.len() >= asked || std::time::Instant::now() >= deadline {
                    break got;
                }
                crate::phase::sleep(std::time::Duration::from_millis(500));
            };
            out["check"] = crate::test_tools::check_result(&plan, &answers);
            out["check"]["tag"] = json!(tag);
            out["check"]["scope"] = json!(args
                .get("scope")
                .and_then(Value::as_str)
                .unwrap_or("player"));
        }
        if name == "hoi4_fire_event" {
            let wait = args
                .get("wait_s")
                .and_then(Value::as_f64)
                .unwrap_or(1.5)
                .clamp(0.0, 10.0);
            crate::phase::sleep(std::time::Duration::from_millis((wait * 1000.0) as u64));
            out["events_open"] = self
                .call_inner(process, "hoi4_events", &json!({}))
                .unwrap_or_else(|e| json!({"error": e}));
        }
        out["logs"] = crate::game_logs::since_for_answer(&self.directory, &logs, log_mark);
        out["run_mark"] = mark.unwrap_or(Value::Null);
        // the console's reply image (kept out of the journal: only its path was observed)
        if let Some(file) = out
            .pointer("/result/observed/console_reply/file")
            .and_then(Value::as_str)
        {
            if let Ok(png) = std::fs::read(file) {
                out[crate::screenshot::IMAGES_KEY] = json!([crate::screenshot::image_item(&png)]);
            }
        }
        Ok(out)
    }
    /// Bind to the owned process already opened from the session manifest.
    #[cfg(target_os = "macos")]
    pub fn bind(process: Arc<dyn Process + Send + Sync>, directory: &Path) -> Result<Self> {
        let keys = Arc::new(
            crate::platform::macos_input::MacKeys::bind_owned(process.clone())
                .map_err(|e| e.during("input binding (window geometry from the in-game idler)"))?,
        );
        Self::bind_with_input(process, directory, keys)
    }
    /// Bind with an already-verified platform input binding for the same process (macOS
    /// `MacKeys`, Linux `X11Input`; the entry point a Windows input backend will use).
    pub(crate) fn bind_with_input(
        process: Arc<dyn Process + Send + Sync>,
        directory: &Path,
        keys: Arc<dyn GameInput>,
    ) -> Result<Self> {
        let config: Config = serde_json::from_slice(&std::fs::read(directory.join("input.json"))?)
            .map_err(|e| Error::new("invalid_input_binding", e.to_string()))?;
        // Every key of every tool, the executor and the daily worker goes through the watch.
        let pause = Arc::new(crate::pause_guard::Watch::for_process(process.clone()));
        let keys: Arc<dyn GameInput> = Arc::new(crate::pause_guard::Watched::new(
            Box::new(keys),
            pause.clone(),
        ));
        let qualification_clock_origin = Instant::now();
        let wall = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| Error::new("invalid_input_binding", e.to_string()))?
            .as_secs_f64();
        let placement_until = qualification_remaining(
            config.construction_placement,
            config.placement_deadline_epoch,
            wall,
        )?
        .map(|duration| qualification_clock_origin + duration);
        let cancellation_until = qualification_remaining(
            config.construction_cancellation,
            config.cancellation_deadline_epoch,
            wall,
        )?
        .map(|duration| qualification_clock_origin + duration);
        let find_open_until = qualification_remaining(
            config.construction_find_open,
            config.find_open_deadline_epoch,
            wall,
        )?
        .map(|duration| qualification_clock_origin + duration);
        let game_identity = process
            .identity()
            .cloned()
            .ok_or_else(|| Error::new("input_unavailable", "Owned process identity required"))?;
        let context = game::clock_context(process.as_ref())
            .map_err(|e| e.during("clock context (game state, idler, playthrough, date)"))?;
        if context.player != config.player {
            return Err(Error::new(
                "invalid_input_binding",
                "Configured player differs from the owned campaign",
            ));
        }
        let proposed = Epoch {
            game: game_identity.clone(),
            campaign: format!("{}:{}", nonce()?, context.playthrough_id),
            player: config.player.clone(),
        };
        // c10, TESTS ONLY: after an in-session save load (module load_save) the old controller is set aside, so this
        // bind starts as a fresh run folder would; never in a campaign or play session
        let testing = crate::session_mode::of(Some(&directory.join("plan.json"))).kind
            == crate::session_mode::Kind::Testing;
        if testing {
            controller_epoch::set_aside_after_load(
                &directory.join("controller-epoch.json"),
                &game_identity,
                &context,
            )?;
        }
        let mut persisted = controller_epoch::ControllerEpoch::open(
            &directory.join("controller-epoch.json"),
            proposed,
            &context,
            true,
        )?;
        let epoch = persisted.epoch()?;
        let journal = Arc::new(Mutex::new(Journal::open(
            &directory.join("clock-actions.jsonl"),
        )?));
        let actions = journal::GameJournal::open(&directory.join("game-actions.jsonl"))?;
        let (_, own) = crate::research::owned_snapshot(process.as_ref())
            .map_err(|e| e.during("own-country snapshot"))?;
        persisted.observe(&epoch, &own.campaign)?;
        let scope = crate::daily_governor::Scope {
            epoch: epoch.clone(),
            anchors: own.campaign.anchors,
            own_country: own.own[0],
            own_status: own.own[1],
        };
        let daily = daily::Controller::bind(directory, &config, scope, own.campaign.date_raw)
            .map_err(|e| e.during("daily controller"))?;
        let receipts = actions.share();
        // hoi4_logs' default mark: the logs as they stood when this server bound the game
        let _ = crate::game_logs::mark(
            directory,
            &crate::game_logs::logs_dir(&user_folder(directory)),
            "session",
        );
        Ok(Self {
            construction_panel: config.construction_panel,
            construction_selection: config.construction_selection,
            construction_navigation: config.construction_navigation,
            construction_placement: config.construction_placement,
            placement_until,
            construction_cancellation: config.construction_cancellation,
            cancellation_until,
            construction_find_open: config.construction_find_open,
            find_open_until,
            daily,
            directory: directory.to_path_buf(),
            keys,
            pause,
            process,
            receipts,
            gate: crate::controller_queue::Gate::new(),
            lane: clock_lane::Lane {
                mirror: Arc::new(Mutex::new(None)),
                journal: journal.clone(),
            },
            state: Arc::new(Mutex::new(Control {
                authority: InputAuthority::new(config.controller, epoch.clone())?,
                journal,
                actions,
                guard: Guard {
                    epoch,
                    anchors: context.anchors,
                    playthrough: context.playthrough_id,
                    latest_date: context.date_raw,
                    persisted,
                    poisoned: false,
                    follow: None,
                    testing,
                    rebased_from: None,
                },
            })),
        })
    }
}

struct ClockBackend<'a> {
    process: &'a dyn Process,
    keys: &'a dyn crate::platform::game_input::GameInput,
    guard: &'a mut Guard,
    authority: &'a InputAuthority,
    token: &'a str,
}
impl ClockBackend<'_> {
    fn live(&self, epoch: &Epoch) -> Result<()> {
        self.authority.authorize(self.token, epoch).map(|_| ())
    }
    fn plan(action: &Action, state: &State) -> Option<Key> {
        match action {
            Action::SetPaused(target) if *target != state.paused => Some(Key::Pause),
            Action::SetSpeed(target) if *target > state.speed => Some(Key::Faster),
            Action::SetSpeed(target) if *target < state.speed => Some(Key::Slower),
            _ => None,
        }
    }
    /// One key, then a bounded wait for the matching memory change.
    fn step(&mut self, action: &Action) -> Result<bool> {
        let before = self.guard.observe(self.process)?;
        self.live(&before.epoch)?;
        let Some(key) = Self::plan(action, &before) else {
            return Ok(true);
        };
        // An open focus tree's search box would take the key as text.
        let _ = panelkit::close_focus_tree(self.process, self.keys);
        self.keys.press_clock(key)?;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let now = self.guard.observe(self.process)?;
            if (now.paused, now.speed) != (before.paused, before.speed) {
                return Ok(Self::plan(action, &now).is_none());
            }
            if Instant::now() >= deadline {
                return Err(Error::new(
                    "input_readback_failed",
                    "Clock state did not change after one ordinary key",
                ));
            }
            crate::phase::sleep(Duration::from_millis(20));
        }
    }
}
/// What the module's clock route did with one clock action.
#[derive(Debug, PartialEq, Eq)]
enum ModuleClock {
    /// the target read back from the game
    Done,
    /// no module, the clock family not opted in, or a refusal before the game was reached: the keys run
    Keys,
}

/// The module post that sets one clock target (pure).
fn module_clock_post(action: &Action) -> Value {
    match action {
        Action::SetPaused(target) => {
            json!({"op": "post", "cmd": "set_game_speed", "pause": i64::from(*target)})
        }
        Action::SetSpeed(target) => {
            json!({"op": "post", "cmd": "set_game_speed", "speed": i64::from(*target)})
        }
    }
}

/// The module request for one clock action, or None when the state already matches (pure).
fn module_clock_request(action: &Action, state: &State) -> Option<Value> {
    match action {
        Action::SetPaused(target) if *target != state.paused => Some(module_clock_post(action)),
        Action::SetSpeed(target) if *target != state.speed => Some(module_clock_post(action)),
        _ => None,
    }
}

/// Whether a module hello serves this clock request: posting on, the clock on the allow-list, and for a pause the
/// scanned pause toggle (pure).
fn module_clock_served(hello: &Value, req: &Value) -> bool {
    // post.enabled is required of every module; the allow-list and the clock block are optional (an older module
    // without them is served by the keys)
    let allowed = hello["post"]["enabled"].as_bool() == Some(true)
        && hello
            .pointer("/post/allow")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|x| x == "set_game_speed"));
    allowed
        && (req.get("pause").is_none()
            || hello.pointer("/clock/pause").and_then(Value::as_bool) == Some(true))
}

/// The module's channel when it serves every clock target of the call, probed before the journal records
/// anything: the write then needs no key preflight (front-most window, game menu closed), no window and no
/// key. None: the keys route as before.
fn module_clock_channel(steps: &[(String, Action)]) -> Option<inproc::Channel> {
    if inproc::mode() == inproc::Mode::Gui || inproc::os_unavailable().is_some() {
        return None;
    }
    let ch = inproc::Channel::connect()?;
    steps
        .iter()
        .all(|(_, a)| module_clock_served(&ch.hello, &module_clock_post(a)))
        .then_some(ch)
}

/// What a clock write needs from the game and the input: the live game and keys (`ClockBackend`), a fake in
/// the tests.
trait ClockIo {
    /// the clock as the guard reads it (campaign identity checked)
    fn observe(&mut self) -> Result<State>;
    /// the caller's lease still holds
    fn live(&self, epoch: &Epoch) -> Result<()>;
    /// before the first key: the owned window front-most, the game menu closed
    fn keys_preflight(&mut self) -> Result<()>;
    /// one ordinary key and its read-back; true when the target stands
    fn key_step(&mut self, action: &Action) -> Result<bool>;
}

impl ClockIo for ClockBackend<'_> {
    fn observe(&mut self) -> Result<State> {
        self.guard.observe(self.process)
    }
    fn live(&self, epoch: &Epoch) -> Result<()> {
        ClockBackend::live(self, epoch)
    }
    fn keys_preflight(&mut self) -> Result<()> {
        self.keys.preflight()?;
        // The game menu pauses the game and swallows the clock keys.
        ui::close_menu(self.process, self.keys)
    }
    fn key_step(&mut self, action: &Action) -> Result<bool> {
        self.step(action)
    }
}

/// One clock action by the module on an open channel, read back by the guard (`io`).
fn module_clock(
    ch: &mut inproc::Channel,
    io: &mut dyn ClockIo,
    action: &Action,
    before: &State,
) -> Result<ModuleClock> {
    let Some(req) = module_clock_request(action, before) else {
        return Ok(ModuleClock::Done);
    };
    io.live(&before.epoch)?;
    let reply = match ch.post_raw(req) {
        Ok(r) => r,
        // the request may have reached the game: never press a key on top of an unknown outcome
        Err(e) if inproc::maybe_sent(&e) => return Err(e),
        Err(_) => return Ok(ModuleClock::Keys),
    };
    let result = reply["result"].as_str().unwrap_or("");
    if reply["ok"].as_bool() != Some(true) {
        if result == "refused_by_game" {
            return Err(Error::new(
                "clock_refused_by_game",
                format!(
                    "the game's own pause control refused: {}",
                    reply["reason"].as_str().unwrap_or("no reason given")
                ),
            ));
        }
        // refused before the game was reached (rate limit, posting off, not resolved): the keys
        if reply
            .get("stage")
            .and_then(Value::as_str)
            .is_none_or(|s| s == "none")
        {
            return Ok(ModuleClock::Keys);
        }
        return Err(Error::new(
            "input_readback_failed",
            format!("the module's clock request did not read back: {reply}"),
        ));
    }
    // the module read the game back; the guard's own read confirms (and checks the campaign identity)
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        let now = io.observe()?;
        if module_clock_request(action, &now).is_none() {
            return Ok(ModuleClock::Done);
        }
        if Instant::now() >= deadline {
            return Err(Error::new(
                "input_readback_failed",
                "the module answered but the clock read differs",
            ));
        }
        crate::phase::sleep(Duration::from_millis(5));
    }
}

/// The clock journal's backend: the game's own controls through the module first (no key, no window focus:
/// the route that still works after an in-session load and inside a batch); the ordinary keys only when the
/// module cannot serve the clock. With the module probed (`module`), the keys' preflight runs only if the
/// module falls back to the keys.
struct ClockWriter<I: ClockIo> {
    io: I,
    module: Option<inproc::Channel>,
    /// the route of the last dispatch: "module", "keys", or "none" (every target already stood)
    route: &'static str,
}

impl<I: ClockIo> ClockWriter<I> {
    fn new(io: I, module: Option<inproc::Channel>) -> Self {
        Self {
            io,
            module,
            route: "none",
        }
    }
}

impl<I: ClockIo> Backend for ClockWriter<I> {
    fn observe(&mut self) -> Result<State> {
        self.io.observe()
    }
    fn preflight(&mut self, _action: &Action, before: &State) -> Result<()> {
        self.io.live(&before.epoch)?;
        if self.module.is_none() {
            self.io.keys_preflight()?;
        }
        Ok(())
    }
    fn dispatch(&mut self, action: &Action, before: &State) -> Result<()> {
        if let Some(ch) = self.module.as_mut() {
            match module_clock(ch, &mut self.io, action, before)? {
                ModuleClock::Done => {
                    self.route = "module";
                    return Ok(());
                }
                // the preflight was skipped for the module: the keys need it now
                ModuleClock::Keys => {
                    self.module = None;
                    self.io.keys_preflight()?;
                }
            }
        }
        self.route = "keys";
        for _ in 0..4 {
            if self.io.key_step(action)? {
                return Ok(());
            }
        }
        Err(Error::new(
            "input_readback_failed",
            "Clock target not reached within four ordinary keys",
        ))
    }
}

/// The clock write's answer: the receipts, the route, and the clock as the last receipt read it back.
fn clock_answer(mut receipts: Vec<Value>, route: &str) -> Value {
    let receipt = receipts.pop().unwrap_or(Value::Null);
    let read =
        json!({"paused": receipt["observed"]["paused"], "speed": receipt["observed"]["speed"]});
    let mut out = json!({"receipt": receipt, "route": route, "clock": read});
    if let Some(first) = receipts.pop() {
        out["speed_receipt"] = first;
    }
    out
}

/// A clock write's arguments as the server reads them (the same code the live call runs): the
/// request id, the lease token and the steps (`<id>-speed` then `<id>` when both targets are
/// given). The core's speed writer's exact arguments are tested through this.
/// The request id, the lease token and the steps of one clock write.
pub(crate) type ClockRequest<'a> = (String, &'a str, Vec<(String, Action)>);

/// Stability and war support from the top bar, for the core economy answer of Linux and Windows.
#[cfg(not(target_os = "macos"))]
pub(crate) fn topbar_shares(process: &dyn Process) -> Result<[Option<f64>; 2]> {
    country_status::shares(process)
}

/// A clock write's pause target (its last SetPaused step; None: a speed only), noted before it runs on every route
/// (`Control` and the clock lane) so the pause watch knows a pause asked from one an order left.
pub(crate) fn clock_pause_target(steps: &[(String, Action)]) -> Option<bool> {
    steps.iter().rev().find_map(|(_, a)| match a {
        Action::SetPaused(p) => Some(*p),
        _ => None,
    })
}

pub(crate) fn clock_request(args: &serde_json::Map<String, Value>) -> Result<ClockRequest<'_>> {
    allowed(args, &["paused", "speed", "request_id", "lease_token"])?;
    let id = string(args, "request_id")?;
    let token = string(args, "lease_token")?;
    let paused = args
        .get("paused")
        .map(|v| {
            v.as_bool()
                .ok_or_else(|| Error::new("invalid_arguments", "Paused must be a boolean"))
        })
        .transpose()?;
    let speed = args
        .get("speed")
        .map(|v| {
            v.as_u64()
                .filter(|v| *v <= 4)
                .map(|v| v as u8)
                .ok_or_else(|| Error::new("invalid_arguments", "Speed must be integer 0..4"))
        })
        .transpose()?;
    let steps = match (paused, speed) {
        (Some(p), Some(v)) => vec![
            (format!("{id}-speed"), Action::SetSpeed(v)),
            (id.to_string(), Action::SetPaused(p)),
        ],
        (Some(p), None) => vec![(id.to_string(), Action::SetPaused(p))],
        (None, Some(v)) => vec![(id.to_string(), Action::SetSpeed(v))],
        (None, None) => {
            return Err(Error::new(
                "invalid_arguments",
                "Supply a clock target: paused, speed or both",
            ))
        }
    };
    Ok((id.to_string(), token, steps))
}

fn string<'a>(args: &'a serde_json::Map<String, Value>, name: &str) -> Result<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new("invalid_arguments", format!("{name} must be a string")))
}
/// The slot layout of the base game, said when a politics call names no slot or a wrong one
/// (players sent 48 such calls in the runs).
const POLITICS_SLOT_HELP: &str = "slot must be 0..7: the slot's position in its category \
    (base game: government 0 mobilization law, 1 trade law, 2 economy law, 3-5 political advisors; \
    research_production 0-3 designers or design companies, 4 industrial concern, 5 theorist; \
    military_staff 0 chief of army, 1 chief of navy, 2 chief of air force, 3-5 high command); \
    the reply's `slots` lists every slot of the category with its holder";
/// The politics category of a call; words players used for one are taken as it, and a wrong
/// one is refused with the three categories and where officer corps spirits are chosen.
fn politics_category(args: &serde_json::Map<String, Value>) -> Result<&'static str> {
    let given = args.get("category").and_then(Value::as_str).unwrap_or("");
    let word = given.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    Ok(match word.as_str() {
        "government" | "law" | "laws" | "advisor" | "advisors" | "political"
        | "political_advisor" | "political_advisors" => "government",
        "research_production" | "designer" | "designers" | "industry" | "theorist" => {
            "research_production"
        }
        "military_staff" | "military" | "staff" | "high_command" | "chiefs" => "military_staff",
        "officer_corps" => {
            return Err(Error::new(
                "invalid_arguments",
                "officer corps spirits are read and picked with hoi4_officer_corps (list:true reads them)",
            ))
        }
        _ => {
            return Err(Error::new(
                "invalid_arguments",
                format!(
                    "category {given:?} unknown: one of government, research_production, military_staff"
                ),
            ))
        }
    })
}
fn allowed(args: &serde_json::Map<String, Value>, keys: &[&str]) -> Result<()> {
    // A request id or lease token on a read is harmless: players add them by habit and a
    // refusal only costs a call (Ethiopia continuation).
    if let Some(bad) = args
        .keys()
        .find(|v| !keys.contains(&v.as_str()) && *v != "request_id" && *v != "lease_token")
    {
        return Err(Error::new(
            "invalid_arguments",
            format!(
                "Unexpected input argument {bad:?}; this tool takes: {}",
                keys.iter()
                    .filter(|k| !matches!(**k, "request_id" | "lease_token"))
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    }
    Ok(())
}

/// The bar's refusal for an army whose card it does not show (armies::execute). Pure.
fn card_not_shown(e: &Error) -> bool {
    e.code == "gui_target_unavailable" && e.message == "Army card not shown"
}

/// bridge c9 slice 2: the game's own answer for each focus key, asked through the in-process module without posting
/// (picks.focus, flag 2): Some(one answer per key; None where the module did not answer or the key is not in the own
/// tree) when the module's picks family is usable in this backend mode, None otherwise (no module, GUI mode, `auto`
/// before the family's live bed passed). Read-only: the module evaluates the game's checks and frees what it built.
pub(crate) fn focus_game_answers(
    process: &dyn Process,
    keys: &[String],
) -> Option<Vec<Option<Value>>> {
    let mut ch = inproc::route("picks")?;
    // c10 (first live core run: 2.5-4.3 s a call, one main-thread job per focus): every key's check in ONE
    // main-thread job (post_many of checks: nothing posted, not counted against the posting rate); the old one-by-one
    // loop below stays for a module that refuses check batches
    if let Some(all) = inproc_picks::focus_checks_many(process, keys) {
        return Some(all);
    }
    // live F70 (-zq): after 128 checks in a minute the module refuses (its stage-2 rate limit); the rows it did not
    // answer carry the refusal ({"unanswered": why}) instead of a silent script fallback
    let mut refused: Option<String> = None;
    // S1936 (591 checks in two minutes, every one FOCUS_OTHER_IN_PROGRESS, each
    // waiting up to 321 ms on the game's main thread: the stream lagged): with a focus running
    // the game answers every key the same, so the first such answer stands for the rest and the
    // game is asked nothing more in this call
    let mut running: Option<Value> = None;
    Some(
        keys.iter()
            .map(|k| {
                if let Some(why) = &refused {
                    return Some(json!({"unanswered": why}));
                }
                if let Some(a) = &running {
                    return Some(a.clone());
                }
                let f = match crate::own_focus::focus_address(process, k) {
                    Ok(f) => f,
                    Err(e) => {
                        return Some(json!({"unanswered": format!("not asked: {}", e.message)}))
                    }
                };
                match inproc_picks::focus_check_why(&mut ch, f) {
                    Ok(Some(a)) => {
                        running = inproc_picks::running_answer(&a, k);
                        Some(a)
                    }
                    Ok(None) => Some(json!({"unanswered": "the module's reply carried no answer"})),
                    Err(why) => {
                        refused = Some(why.clone());
                        Some(json!({"unanswered": why}))
                    }
                }
            })
            .collect(),
    )
}

/// The script reading of hoi4_focus_available with the game's own answers laid over it: where the game answered, its
/// answer is the go/no-go (`state`, `state_source: "game"`), the script's verdict stays as `script_state`; where it did
/// not, the row is unchanged (`state_source: "script"`).
pub(crate) fn merge_focus_answers(report: &mut Value, answers: Option<Vec<Option<Value>>>) {
    inproc_picks::merge_answers(report, answers)
}

/// Pure resource/industry reads; also reachable without any input binding
/// through the `macprobe` helper binary.
pub fn read_only_call(process: &dyn Process, name: &str) -> Result<Value> {
    match name {
        "hoi4_resources" => resources::resources(process),
        "hoi4_production_shortages" => resources::production_shortages(process),
        "hoi4_industry" => resources::industry(process),
        "hoi4_supply" => supply::report(process, 0.7),
        "hoi4_economy_detail" => economy_detail::detail(process),
        // Probe-only (macprobe): raw bytes of an own army object, for mapping fields.
        n if n.starts_with("dbg_army_bytes:") => armies::debug_bytes(process, &n[15..]),
        n if n.starts_with("dbg_rows:") => armies::debug_rows(process, &n[9..]),
        n if n.starts_with("dbg_wing:") => airact::debug_wing(process, &n[9..]),
        n if n.starts_with("dbg_card:") => armies::debug_card(process, &n[9..]),
        n if n.starts_with("dbg_hex:") => occupation::debug_hex(process, &n[8..]),
        n if n.starts_with("dbg_country:") => occupation::debug_country(process, &n[12..]),
        "dbg_states" => occupation::debug_states(process),
        n if n.starts_with("dbg_provinces:") => occupation::debug_provinces(process, &n[14..]),
        "dbg_event" => events::debug_event(process),
        "hoi4_war_stats" => war_stats::stats(process, &serde_json::Map::new()),
        "hoi4_alerts" => alerts::alerts(process),
        "hoi4_war_stats_all" => {
            let mut args = serde_json::Map::new();
            args.insert("all".into(), json!(true));
            war_stats::stats(process, &args)
        }
        "hoi4_occupation" | "hoi4_occupation_all" => {
            let exe = &process
                .identity()
                .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
                .exe;
            let mut args = serde_json::Map::new();
            if name.ends_with("_all") {
                args.insert("scope".into(), json!("all"));
            }
            occupation::occupation(process, &mapdata::game_dir(exe)?, &args)
        }
        n if n.starts_with("dbg_owner:") => panelkit::debug_owner(process, &n[10..]),
        n if n.starts_with("dbg_deep:") => panelkit::debug_deep(process, &n[9..]),
        n if n.starts_with("dbg_widget:") => panelkit::debug_widget_anywhere(process, &n[11..]),
        "dbg_alerts" => panelkit::debug_alerts(process),
        n if n.starts_with("dbg_widget_idler:") => panelkit::debug_widget_idler(process, &n[17..]),
        n if n.starts_with("dbg_image_save:") => panelkit::debug_image_save(process, &n[15..]),
        "dbg_popups" => panelkit::debug_popups(process),
        n if n.starts_with("dbg_container:") => {
            let a = u64::from_str_radix(n[14..].trim_start_matches("0x"), 16).unwrap_or(0);
            ui::read(process, |r, i| {
                let as_container = crate::gui_tree::container(r, a, i).ok().flatten();
                let target = as_container.unwrap_or(a);
                let name = crate::gui_tree::name(r, target, i)
                    .ok()
                    .flatten()
                    .or_else(|| crate::gui_tree::name(r, a, i).ok().flatten());
                let kids: Vec<serde_json::Value> = crate::gui_tree::children(r, target)
                    .unwrap_or_default()
                    .into_iter()
                    .take(30)
                    .map(|c| serde_json::json!(crate::gui_tree::name(r, c, i).ok().flatten()))
                    .collect();
                Ok(
                    serde_json::json!({"container": as_container.map(|c| format!("{c:#x}")), "name": name, "children": kids, "vtable": format!("{:#x}", r.u64(a).unwrap_or(0).wrapping_sub(i))}),
                )
            })
        }
        n if n.starts_with("dbg_scan_view:") => {
            // dbg_scan_view:SLOT[/HOP/HOP...]:NAME (hex)
            let (path, name) = n[14..].split_once(':').unwrap_or(("128", ""));
            let mut parts = path
                .split('/')
                .map(|p| u64::from_str_radix(p, 16).unwrap_or(0));
            let slot = parts.next().unwrap_or(0x128);
            let hops: Vec<u64> = parts.collect();
            ui::read(process, |r, i| {
                panelkit::scan_path_for_root(r, i, slot, &hops, name)
            })
            .map(|v| serde_json::json!(v))
        }
        n if n.starts_with("dbg_slot_object:") => panelkit::debug_slot_object(process, &n[16..]),
        "dbg_mio_list" => mio_act::debug_list(process),
        "dbg_line_roster" => mio_act::debug_line_roster(process),
        n if n.starts_with("dbg_find_text:") => mio_act::debug_find_text(process, &n[14..]),
        "dbg_factions" => diplomacy_state::debug_factions(process),
        "dbg_views" => panelkit::debug_views(process),
        n if n.starts_with("dbg_find_root:") => panelkit::debug_find_root(process, &n[14..]),
        n if n.starts_with("dbg_tree:") => panelkit::debug_tree(process, &n[9..]),
        n if n.starts_with("dbg_bytes:") => panelkit::debug_bytes(process, &n[10..]),
        "dbg_camera" => ui::read(process, |r, i| {
            let v = screenmap::view_matrix(r, i)?;
            Ok(json!({"height": screenmap::camera_height(r, i)?, "x": v[12], "z": v[14]}))
        }),
        _ => Err(Error::new(
            "capability_unavailable",
            "Unknown read-only tool",
        )),
    }
}

impl MacClock {
    /// Refuse a declaration of war when a country that would join the war borders the
    /// player and the shared border is not held: every own border state toward it needs a
    /// division and the border at least two divisions per state.
    fn check_war_widening(&self, process: &dyn Process, target: &str) -> Result<()> {
        let (joiners, weak) = Self::war_risk(process, target)?;
        if weak.is_empty() {
            return Ok(());
        }
        Err(Error::new(
            "war_would_widen",
            format!(
                "Declaring on {target} also brings in {} (faction, guarantors, overlord/subjects). Borders not held \
                 (need a division in every border state and two per state): {}. Nothing was sent. Cover these \
                 borders with fronts first (hoi4_front_plan, hoi4_army_front), or pass accept_widening:true \
                 to declare anyway.",
                if joiners.is_empty() { "nobody else".to_string() } else { joiners.join(", ") },
                weak.join("; ")
            ),
        ))
    }
    /// (countries that would join a war on `target`, borders with them that are not held).
    fn war_risk(process: &dyn Process, target: &str) -> Result<(Vec<String>, Vec<String>)> {
        let joiners = diplomacy_state::war_joiners(process, target)?;
        let exe = &process
            .identity()
            .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
            .exe;
        let report = wars::wars(process, &mapdata::game_dir(exe)?, &serde_json::Map::new())?;
        let mut weak = Vec::new();
        for row in report["borders"].as_array().into_iter().flatten() {
            let Some(tag) = row["neighbour_tag"].as_str() else {
                continue;
            };
            if tag != target && !joiners.iter().any(|j| j == tag) {
                continue;
            }
            let states = row["own_border_states"].as_array().map_or(0, Vec::len) as i64;
            let held = row["own_divisions_in_border_states"].as_i64().unwrap_or(0);
            let uncovered = row["uncovered_own_border_states"]
                .as_array()
                .map_or(0, Vec::len);
            if uncovered > 0 || held < 2 * states {
                weak.push(format!(
                    "{tag}: {held} divisions in {states} border states, {uncovered} empty"
                ));
            }
        }
        Ok((joiners, weak))
    }
}

/// Every macOS tool descriptor (name, description, input schema); no session needed, so the
/// catalogue can be listed offline (`hoi4-live-native --list-tools`).
/// Where the running game's files are: the install, the content folder the readers use (the
/// install, or the install with the enabled mods layered over it), and the DLCs the user
/// folder switches off (None when its `dlc_load.json` cannot be read).
pub(crate) struct GameContent {
    pub install: std::path::PathBuf,
    pub content: std::path::PathBuf,
    pub disabled_dlcs: Option<Vec<String>>,
}
/// Each law key with whether the game shows it and what could not be judged.
type LawsShown = Vec<(String, crate::plan_predicate::Truth, Vec<String>)>;

/// The occupation laws of the running game's content and whether the game shows each to the
/// player named in a hoi4_occupation read (tag, date).
fn occupation_laws(
    exe: &str,
    read: &Value,
) -> Result<(std::sync::Arc<Vec<occlaw::Law>>, LawsShown)> {
    let found = game_content(exe)?;
    let laws = occlaw::laws(&found.content);
    if laws.is_empty() {
        return Err(Error::new(
            "map_data_unavailable",
            "No occupation laws in common/occupation_laws",
        ));
    }
    let player = read["player"].as_str().unwrap_or("");
    // "1936-01-01 12:00" (the date part only)
    let date = read["date"]["iso"]
        .as_str()
        .and_then(|d| d.split(' ').next())
        .and_then(crate::focus_rules::date);
    let dlcs = crate::focus_rules::live::Dlcs::read(&found.install, found.disabled_dlcs.as_deref());
    let rules = crate::focus_rules::Catalog::load(&found.content);
    let known = occlaw::known(&found.content, player, date);
    let rows = occlaw::shown(&laws, &rules, known, Some(&dlcs));
    Ok((laws, rows))
}
pub(crate) fn game_content(exe: &str) -> Result<GameContent> {
    let install = mapdata::install_dir(exe)?;
    // the texts read from this folder follow the game's own language (loc.rs)
    loc::note_game(exe);
    Ok(GameContent {
        content: modlayer::content_dir(&install, exe).unwrap_or_else(|| install.clone()),
        disabled_dlcs: modlayer::disabled_dlcs(exe),
        install,
    })
}
pub fn mac_tool_list() -> Vec<Value> {
    vec![
        country_status::tool(),
        diplomacy_state::tool(),
        diplomacy_state::countries_tool(),
        occupation::tool(),
        occlaw::tool(),
        war_stats::tool(),
        battles::tool(),
        alerts::tool(),
        json!({"name":"hoi4_peace_status","description":"Read-only: whether the peace conference window is open and, when it is, the texts it shows (current player, score, bidding phase, turns left). Without a conference it returns the route an ordinary player takes (actions list, states on the conference map, End turn). NOT validated live while a conference is open (no war was fought in the qualification game); no peace action tool exists yet.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        trade::tool(),
        trade::set_tool(),
        trade::auto_import_tool(),
        naval::fleets_schema(),
        json!({"name":"hoi4_fleet_mission","description":"Give one own task force a mission with the game's ordinary mission buttons (Strategic Navy map mode F2, fleet card, the task force entry's Select button, the mission button; the map mode is restored afterwards). Missions: patrol, strike_force, convoy_raiding, convoy_escort, mine_laying, mine_sweeping, training, invasion_support (all operate in the fleet's assigned sea regions; add regions with hoi4_fleet_region first) and hold (cancel the mission and sail to the closest port). Typed refusals before any input: task_force_unknown, task_force_ambiguous, nothing_to_change, no_assigned_region, reserve_fleet; found while driving: mission_unavailable (the game disables the button, e.g. mine missions without the technology). Verified from the task force's mission code in memory (hold 0, patrol 1, strike force 2, convoy raiding 3, convoy escort 4, training 7, invasion support 9 read back live). One mission per call; the ships sail when the game runs.","inputSchema":{"type":"object","properties":{"task_force":{"type":"string","maxLength":128},"mission":{"type":"string"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["task_force","mission","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_fleet_region","description":"Add a sea region to a fleet's area of operation (or remove it with remove:true) with ordinary input: Strategic Navy map mode, the Find view centres `state_id` (a coastal state next to the sea), left clicks on the map read the sea region names from the game's region view until `region` (exact display name, e.g. 'Eastern North Sea', 'Danish Belts') is found, then the fleet card and a right click on that region (remove: the remove-region button first). Typed refusals: fleet_unknown, already_assigned, region_not_assigned, reserve_fleet; region_not_found lists the sea regions seen (nothing is ordered then); mission_unavailable when the game disables the remove button. The fleet's task forces patrol/escort/raid in this area. Verified from the fleet's region list in memory (hoi4_fleets assigned_regions).","inputSchema":{"type":"object","properties":{"fleet":{"type":"string","maxLength":128},"region":{"type":"string","maxLength":96},"state_id":{"type":"integer","minimum":1,"maximum":4095},"remove":{"type":"boolean"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["fleet","region","state_id","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_fleet_admiral","description":"Put an admiral in command of an own fleet (or unassign with unassign:true) through the fleet panel's 'Select Commander' list: Strategic Navy map mode, the fleet card, the commander portrait, the admiral's row (scrolled into view), a confirmation when he leads another fleet. With list:true it only opens the list and returns the admirals it offers (name, skill) without assigning. Typed refusals before input: fleet_unknown, reserve_fleet, nothing_to_change; unknown_commander lists the names offered. Verified from the fleet's leader in memory. The admirals' skills, traits and rank are the list's own; an admiral who leads another fleet is moved (the game's confirmation is accepted).","inputSchema":{"type":"object","properties":{"fleet":{"type":"string","maxLength":128},"admiral":{"type":"string","maxLength":96},"unassign":{"type":"boolean"},"list":{"type":"boolean"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["fleet","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_naval_production_options","description":"Read-only (memory, no input): the ship and convoy designs the Production panel can build (not decommissioned) with their equipment keys and existing lines, and the own naval production lines with their line index and dockyard count; each design and line says whether it builds convoys (`convoy`). Use the equipment key and optional design id with hoi4_production_add; ship and convoy lines are added through the Production panel's naval category.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        json!({"name":"hoi4_fleet_create","description":"Found a new fleet from one own task force with the game's ordinary controls: Strategic Navy map mode, the task force's fleet card, its Select button, then the bottom bar's '+' (new fleet) card; the new fleet holds exactly that task force and gets the game's default name (see hoi4_fleets). Typed refusals before input: task_force_unknown, task_force_ambiguous, nothing_to_change (already alone in its fleet), reserve_fleet. Verified from the fleet list in memory (one more fleet, holding only that task force). Use hoi4_fleet_mission / hoi4_fleet_region / hoi4_fleet_admiral on the new fleet afterwards.","inputSchema":{"type":"object","properties":{"task_force":{"type":"string","maxLength":128},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["task_force","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_navy_ui","description":"DEBUG ONLY (never listed to a player): dump the naval UI tree or send one ordinary input.","inputSchema":{"type":"object","properties":{"op":{"type":"string"},"root":{"type":"string"},"path":{"type":"string"},"depth":{"type":"integer"},"index":{"type":"integer"},"items":{"type":"boolean"},"x":{"type":"number"},"y":{"type":"number"},"code":{"type":"integer"},"letter":{"type":"string"},"pixels":{"type":"integer"},"lease_token":{"type":"string"}},"required":["op","lease_token"],"additionalProperties":false}}),
        naval::convoys_schema(),
        stockpile::tool(),
        airread::schema(),
        designs::schema(),
        paradrop::schema(),
        doctrines::tool(),
        mios::tool(),
        intelligence::tool(),
        research_extras::tool(),
    ]
    .into_iter()
    .chain(resources::tools())
    .chain([economy_detail::tool()])
    .chain([
        construction_open::tool(),
        construction_select::tool(),
        construction_find::tool(),
        construction_place::tool(),
        construction_cancel::tool(),
        construction_find_open::tool(),
        daily::Controller::tool(),
        json!({"name":"hoi4_plan","description":"Read or change the standing plan (plan.json in the run directory): research priorities, focus path, construction, training, production, politics, decisions. {op:get} returns it; {op:set, plan:{...}} merges the given keys (null removes a key); {op:request_revision, reason} asks for a revised plan (written to the change feed as revision_requested; the plan in force stays until plan_revised: the reply says applied false, nothing in the executor changes; to change what it does now use {op:set}). hoi4_plan_run carries it out.","inputSchema":{"type":"object","oneOf":[{"properties":{"op":{"const":"get"}},"required":["op"],"additionalProperties":false},{"properties":{"op":{"const":"set"},"plan":{"type":"object"}},"required":["op","plan"],"additionalProperties":false},{"properties":{"op":{"const":"request_revision"},"reason":{"type":"string","minLength":1,"maxLength":300}},"required":["op","reason"],"additionalProperties":false}]}}),
        json!({"name":"hoi4_peace_options","description":"Read the open peace conference from its window: header (current player, own remaining points = current_score, world tension, bidding phase, turn), which controls are usable (demand kinds take_state/liberate/puppet/force_government/take_navy, end turn, done), participant, available-action and bid lists as the window shows them, and for the asked `states` their owner and occupier. Costs are not stored: a state's tooltip shows them and hoi4_peace_take reports each state's cost as the score drop. No lease, no input. validated:false (no conference was arranged live; procedure in docs/dev/PLAYBOOK_TOOL_GAPS.md).","inputSchema":{"type":"object","properties":{"states":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"maxItems":16}},"additionalProperties":false}}),
        json!({"name":"hoi4_peace_take","description":"In the open peace conference, choose the demand kind (default Take State; puppet:true = Puppet; release:true = Liberate) and add each listed state from the conference's own state list (country rows expand into state rows; Find and a map click as fallback), verifying each through the drop of the window's score; reports each state's cost. Refusals before input: no_conference_open, round_not_ready, action_not_available, unknown_state, state_not_offered (own state), cost_exceeds_points. `max_cost` stops after a state dearer than it. Nothing is submitted. validated:false. `force_government` (the force-government demand on the country owning the state) is not yet built: refused with not_yet_built.","inputSchema":{"type":"object","properties":{"states":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"minItems":1,"maxItems":8},"puppet":{"type":"boolean"},"release":{"type":"boolean"},"force_government":{"type":"boolean"},"max_cost":{"type":"number","minimum":0},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["states","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_peace_submit","description":"Submit Demands for the round (the conference's end-turn button; one submission per round under the blind-bid rules). Refused before input with round_not_ready or no_conference_open. Verified when the header (phase, turn, score of the turn) changes or the window closes. validated:false.","inputSchema":{"type":"object","properties":{"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_peace_exit","description":"Leave the peace conference (the Confirm and Exit / done button and the OK of its confirmation); accepted bids persist. Refused before input with exit_not_available or no_conference_open. Verified when the conference window closes. validated:false.","inputSchema":{"type":"object","properties":{"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_plan_run","description":"Carry out the standing plan for up to `seconds` (default 60): answer news and single-option events, fill empty research slots and the focus slot from the plan's lists, make planned politics picks and decisions, keep the training queue, put idle military factories on the priority lines and spend idle civilian factories on planned construction. Every step is an ordinary verified action under the given lease; the game is never paused. Returns early when a choice event needs the model or a peace conference opens. Use it instead of hoi4_wait_for while nothing else needs attention.","inputSchema":{"type":"object","properties":{"seconds":{"type":"integer","minimum":1,"maximum":300},"lease_token":{"type":"string"}},"required":["lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_input_lease","description":"Exclusive configured-controller lease for ordinary macOS input. Acquire uses holder; renew/release use only lease_token. Status takes only op. Observations do not need a lease.","inputSchema":{"type":"object","oneOf":[
            {"properties":{"op":{"const":"acquire"},"holder":{"type":"string"},"seconds":{"type":"integer","minimum":30,"maximum":900}},"required":["op","holder"],"additionalProperties":false},
            {"properties":{"op":{"const":"renew"},"lease_token":{"type":"string"},"seconds":{"type":"integer","minimum":30,"maximum":900}},"required":["op","lease_token"],"additionalProperties":false},
            {"properties":{"op":{"const":"release"},"lease_token":{"type":"string"}},"required":["op","lease_token"],"additionalProperties":false},
            {"properties":{"op":{"const":"status"}},"required":["op"],"additionalProperties":false}]}}),
        json!({"name":"hoi4_research_start","description":"Start an own technology in a research slot (an empty one, or a busy one with replace:true, which switches that slot to this technology; without `slot` the first empty slot is used) with ordinary input (research panel, slot, folder tab, tile, Research), each click located from the live GUI and each stage verified from memory; succeeds only when the slot holds the technology. Refuses researched (code already_researched), already-assigned or busy-slot targets before any input. A tile scrolled out of view is refused. Stable request_id; every request ends in a terminal receipt (action_unconfirmed: the effect was not observed and the request is closed; read the state again before sending a fresh one).","inputSchema":{"type":"object","properties":{"technology":{"type":"string","maxLength":128},"slot":{"type":"integer","minimum":0,"maximum":15},"replace":{"type":"boolean"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["technology","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_focus_start","description":"Start an own national focus with ordinary input (politics panel, focus button, drag-panning the tree until the node is in view, the node, Start), each target located from the live GUI and each stage verified from memory; succeeds only when own focus progress names the focus as active. Refuses before input: a completed focus (focus_completed), the active one (nothing_to_change), any while another focus is active (focus_slot_busy, naming it). Typed errors: focus_not_available (the detail window opened but the game disables Start: requirements unmet or an exclusive focus taken; Start was not clicked), focus_detail_not_opened (the node click was sent, no detail window read; re-observe before retrying), ui_blocked (names the notice pop-up classes and open events still shown). Stable request_id; every request ends in a terminal receipt (action_unconfirmed: the effect was not observed and the request is closed; read the state again before sending a fresh one). CONTINUOUS FOCUS (instead of focus): `continuous` {action: list} lists the game's continuous focuses (common/continuous_focus, mods included: id, name, palette) and the active one (read from memory); {action: set, focus: ID or name} makes it the continuous focus; {action: drop} stops the active one. Set and drop go only through the in-process module's cfocus family (no mouse path; HOI4_BACKEND=inprocess until S34-CFOCUS): nothing_to_change and continuous_focus_unknown before any post, then the game's own check (refused_by_game_check: the palette not unlocked yet, the focus not allowed or available for us, nothing active to drop; nothing posted). Verified by memory (the active continuous focus).","inputSchema":{"type":"object","properties":{"focus":{"type":"string","maxLength":128},"continuous":{"type":"object","properties":{"action":{"type":"string","enum":["list","set","drop"]},"focus":{"type":"string","maxLength":128}},"required":["action"],"additionalProperties":false},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_production_add","description":"Add one own military or naval production line for a base equipment type (e.g. infantry_equipment, artillery_equipment, light_tank_equipment, fighter_equipment) with ordinary input: production panel, category button, the design in the selection window, then +/- until the line requests the given factories. Verified from the own line collection. Refuses equipment with no producible design. Optional `design` (a design id or design name from hoi4_designs / hoi4_design_create, same equipment type) picks that exact variant in the selection window instead of the first listed one. Ship hulls (ship_hull_*) and convoys (convoy_*) are added through the naval category; see hoi4_naval_production_options. The line gets no military-industrial organisation (the design is Shift+clicked past the organisation chooser); `organization` (the organisation's script key, as hoi4_mios lists it) is not yet built: it is refused with not_yet_built before any input.","inputSchema":{"type":"object","properties":{"equipment":{"type":"string","maxLength":128},"factories":{"type":"integer","minimum":1,"maximum":150},"design":{"anyOf":[{"type":"integer","minimum":1},{"type":"string","maxLength":128}]},"organization":{"type":"string","maxLength":128},"bulk":{"type":"boolean","description":"Factories by the game's Ctrl+Click (+5) and Shift+Click (+10) steps, each read back; a chord the game does not take falls back to single clicks. Off until its live probe passes."},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["equipment","factories","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_production_priority","description":"Move an own production line in the production view's priority order (a line higher in the list gets resources and factories first, so shortages and lost factories hit the bottom lines): the line's arrows (increase_priority, decrease_priority), Shift+click for to:top or to:bottom. The line is addressed like hoi4_production_set (line = entry_index from hoi4_production_lines, with its equipment). Verified by the line's place in the view's list (receipt detail: place before and after, the shown order).","inputSchema":{"type":"object","properties":{"line":{"type":"integer","minimum":0,"maximum":2047},"equipment":{"type":"string","maxLength":128},"to":{"type":"string","enum":["top","up","down","bottom"]},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["line","equipment","to","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_production_set","description":"factories 0 removes the line (its close button). Set the requested factories of an own production line, addressed by its entry_index and equipment_id from hoi4_production_lines, with the line's ordinary +/- buttons (bulk: Ctrl +5 and Shift +10 clicks); each click is verified from memory. 0 keeps the line with no factories.","inputSchema":{"type":"object","properties":{"line":{"type":"integer","minimum":0,"maximum":2047},"equipment":{"type":"string","maxLength":128},"factories":{"type":"integer","minimum":0,"maximum":150},"bulk":{"type":"boolean","description":"Factories by the game's Ctrl+Click (+5) and Shift+Click (+10) steps, each read back; a chord the game does not take falls back to single clicks. Off until its live probe passes."},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["line","equipment","factories","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_construction_add","description":"Queue more of a building in an own state with ordinary input: construction panel, the building button, the game's Find view to centre the state (F, state_id, Return), then clicks at the screen centre. Verified from the own construction queue (the building located in that state); placement mode is switched off afterwards. Typed errors: building_select_failed (the building button click was sent, the selection never named it, no map click was sent), no_free_slot_or_not_allowed (one centre click did not raise the queue in the state: likely no free slot or building not allowed, not proven; check hoi4_state_slots; never repeat blindly), ui_blocked (names the notice pop-up classes and open events). Building keys: arms_factory, industrial_complex, dockyard, infrastructure, air_base, anti_air_building, radar_station, synthetic_refinery, fuel_silo, rocket_site, ... Province buildings (supply_node = supply hub, naval_base, bunker, coastal_bunker) are clicked on a province: pass province_id, or the tool tries the state's provinces nearest the centre in turn until the game accepts one (a supply hub needs a province the game allows, usually on a railway). Railways (rail_way) are not supported.","inputSchema":{"type":"object","properties":{"building":{"type":"string","maxLength":64},"state_id":{"type":"integer","minimum":1,"maximum":4095},"province_id":{"type":"integer","minimum":1,"maximum":99999},"count":{"type":"integer","minimum":1,"maximum":10,"default":1},"fill":{"type":"boolean","description":"With bulk: count is every free slot of the building in the state: the first click is the game's Shift+Click (build the maximum amount), read back from the queue; plain clicks finish the count when the game took it as one."},"bulk":{"type":"boolean"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["building","state_id","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_politics_options","description":"List the ideas offered for one politics slot (opens the slot's selection window and closes it again; changes nothing). category: government (slots 0 mobilization law, 1 trade law, 2 economy law, 3-5 political advisors), research_production (slots 0 tank, 1 naval, 2 aircraft and 3 materiel designer, 4 industrial concern, 5 theorist; with Arms Against Tyranny the designer slots hold Military Industrial Organizations: hoi4_mio_* tools) or military_staff (slots 0 chief of army, 1 chief of navy, 2 chief of air force, 3-5 high command). A slot index is the slot's position in its category, the order of the slot lines in the game's common/idea_tags (a mod can change it); an advisor is hired from a slot of its own kind, so a high command advisor needs slot 3, 4 or 5. Returns each idea key with the game's enabled state, the slot's current idea, and slots: every slot of the category with its index and what it holds now. slots_only:true reads only the holders (current and slots) from game memory: no window, no input, no options; with ideas (idea keys) it also lists those ideas as options with their cost and effects from the game's scripts (enabled unread).","inputSchema":{"type":"object","properties":{"category":{"type":"string","enum":["government","research_production","military_staff"]},"slot":{"type":"integer","minimum":0,"maximum":7},"slots_only":{"type":"boolean"},"ideas":{"type":"array","items":{"type":"string"}},"lease_token":{"type":"string"}},"required":["category","slot","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_politics_choose","description":"Take an idea (law, advisor, designer) for one politics slot with ordinary input; verified when the slot holds the idea in memory. Refuses ideas the game disables. Same category/slot numbering as hoi4_politics_options (military_staff: 0 chief of army, 1 chief of navy, 2 chief of air force, 3-5 high command; research_production: 5 theorist); the idea must be one the slot offers, so use a slot of the idea's own kind.","inputSchema":{"type":"object","properties":{"category":{"type":"string","enum":["government","research_production","military_staff"]},"slot":{"type":"integer","minimum":0,"maximum":7},"idea":{"type":"string","maxLength":128},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["category","slot","idea","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_decisions_list","description":"Open the decisions panel and list offered decisions (key, enabled by the game, whether a timer for it is running). With facts (decision keys), also what can make each takeable from the game's scripts: the input classes of its visible and available triggers (focus, war, territory with the states named, flag a script changes, date, power, other), fire_only_once, days_remove, days_re_enable. Changes nothing.","inputSchema":{"type":"object","properties":{"lease_token":{"type":"string"},"facts":{"type":"array","items":{"type":"string","maxLength":128},"maxItems":64},"source":{"type":"string","enum":["auto","panel","compare"],"description":"auto (default): the module's read first, the panel when it did not read; panel: always the panel listing; compare: the module's read and the panel listing one after the other, and the keys each has that the other lacks (a check of the module's read against the player's own panel; equal must be true)"}},"required":["lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_decision_take","description":"Take an own decision with ordinary input (decisions panel, its row, select; the game's confirmation for exactly this decision is accepted). Verified when the decision view shows it taken (timer started, entry gone or disabled). Refuses decisions the game disables, and before input with insufficient_political_power a decision whose script cost (common/decisions, a plain number) is above the political power held: the game draws it enabled and a click does nothing. A targeted decision has one row per target: pass `target` (part of the row title as hoi4_decisions_list shows it, e.g. the target country's name) to pick that row.","inputSchema":{"type":"object","properties":{"decision":{"type":"string","maxLength":128},"target":{"type":"string","maxLength":96},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["decision","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_division_templates","description":"Own division template names (for hoi4_train) and how many training lines each has queued. Pure read; no lease needed.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        json!({"name":"hoi4_train","description":"Queue `count` divisions of an own template in ONE training queue with ordinary input: the template's Train button creates the queue, its + sets each line to train one division (the game's default is infinite: a line that trains forever), then Add Unit adds the other lines in parallel; the queue gets the own state deploy_state_id as location (a queue without a location never deploys). Each step is verified on the queue in memory (amount, line count). In process (family training) the template's standing queue that deploys to the same state takes the new lines instead (one queue per template; reply reused_queue, lines_before).","inputSchema":{"type":"object","properties":{"template":{"type":"string","maxLength":128},"count":{"type":"integer","minimum":1,"maximum":24},"deploy_state_id":{"type":"integer","minimum":1,"maximum":4095},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["template","count","deploy_state_id","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_deploy_locations","description":"Give every training line without a deployment location the own state state_id (Find view, the line's location button, one click on the state). Lines without a location never deploy. Verified by the lines' deployment provinces.","inputSchema":{"type":"object","properties":{"state_id":{"type":"integer","minimum":1,"maximum":4095},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["state_id","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_armies","description":"Own armies (name, division ids, division_limit: the divisions its commander leads without penalty, the game's base plus his traits; per army group army_limit: the armies its field marshal leads; threat: the share of the land around each army that others hold, encirclement_risk from 70%; fuel_use_base: held pieces x each variant's fuel_consumption summed over the army's divisions, the equipment's own figure before the defines' multipliers, 0 = its divisions burn no fuel, null = unreadable; fuel_burning_divisions: how many burn any) and unassigned division ids (unassigned_by_state: per state the ids and shared_with, the armies standing in the same provinces and how many of them each shares). Per army `planning` {mean, min, max} is its divisions' planning bonus (0..1, 0.3 = 30%); it grows while the army holds a front or plan and stops at a cap the game computes from generals, technology and the HQ distance (not stored: a value that has stopped rising has reached it). threat:false skips the threat reads. Per army and per army group `plan` reads every battle-plan order from the game itself (what the battle-plan bar and the map arrows show): kind (front, offensive, fallback, area_defense), id, executing, divisions assigned; for a line its provinces count, its two end provinces, the states along it, the owner's divisions standing on it and the most in one province; per front its offensives with the arrow's states and the target line (provinces, ends, states, i.e. how deep and wide the advance goes); an area defence lists its states. An army inside an army group whose own plan is [] follows the group's orders. Per army `experience` {levels: divisions per level (green, trained, regular, seasoned, veteran: the defines' UNIT_EXP_LEVELS), lowest, mean (0..1), exercising, training_max_level (the defines' TRAINING_MAX_LEVEL), at_training_max: every division at or above it, so an exercise gains nothing more; unread} and top-level `division_experience` {id: {experience, level}}; {unavailable: why} on a build where experience is not value-proven. Pure read; no lease needed. Every army tool takes an army by its name or by its plan role (army_layout name_hint such as \"North_strike\", the army the executor bound to it; the reply names it in army_resolved).","inputSchema":{"type":"object","properties":{"threat":{"type":"boolean"},"abroad":{"type":"array","items":{"type":"string","maxLength":64},"maxItems":256,"description":"division ids sent abroad as volunteers (a send's receipt names them in detail.sent): they stand in the receiver's division list, so the read looks them up there and lists their army (commander, army group, states, plan) with the own ones; the ids are remembered for the rest of the session (every later read includes them)"}},"additionalProperties":false}}),
        json!({"name":"hoi4_army_state","description":"The player's own armies as ONE structure, read by the in-process module between two frames (any backend: a read never depends on the order backend; it needs only the loaded module): every own division (id, army, province, strength and organisation as [current, max] in the game's units, template, the plan order holding it) and every own army and army group (id, name, parent army group, commander, top plan order ids). Each answer has epoch and gen: send them back as epoch and since to get only the rows changed since then and the ids gone (full:false), a small answer while little moves. facts names where each field comes from (scanned from the game's code, or the build's verified layout). Own data only; other countries' units are never read here. Pure read; never pauses.","inputSchema":{"type":"object","properties":{"epoch":{"type":"string","maxLength":16},"since":{"type":"integer","minimum":0}},"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
        json!({"name":"hoi4_army_front","description":"Give an own army a front-line order along the border nearest a state. With an explicit in-process backend (not yet under auto) and the plan-root family usable, a state alone goes in process: the own border facing that state against its controller, bound to the game's own front sections (as against does: the line is the whole section there), nothing clicked (receipt action by_state); from_state / from_states always take the drag, which draws that stretch only. Otherwise: army card, front-line drawing (Z), Find view centres the state, one click on the nearest highlighted border; with from_state (an own state touching state_id) a drag along that stretch of border only, a narrow front for a mobile army; with from_states (2-12 own states side by side) a drag along the border between those states and the land of state_id's controller only: one army group's own piece of a border that two groups share. Verified by a battle-plan order id the army did not have (a front may take the place of its area defence). state_id may be left out with against (+ own_states): the in-process front along the contact of those own states with that enemy. When the game binds the new root to its whole theatre front section (wider than asked) the receipt is Verified with detail.wider_than_asked (the new orders, span_states: every state the line holds) and front_cut (the asked provinces no section holds), so an offensive can still be attached; narrow:true draws only the contact of own_states by the drag instead. A front not placed answers no_border (no land the player controls touches the state) or front_not_offered (the border exists; the own states facing it are named for an area defence or a move instead).","inputSchema":{"type":"object","properties":{"army":{"type":"string"},"state_id":{"type":"integer","minimum":1,"maximum":4095},"from_state":{"type":"integer","minimum":1,"maximum":4095},"from_states":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"minItems":2,"maxItems":12},"provinces":{"type":"array","items":{"type":"integer","minimum":1,"maximum":99999},"minItems":1,"maxItems":1024,"description":"in-process only (family orders): the front's own provinces in drawing order; no drag. Each piece of the line on one theatre front section (the border against one enemy) becomes its own plan root (family orders2: one line per border for the whole group, the Shift+click form), all created in this call, each with its share of the group's divisions by length and place (the fronts the group already has included). Provinces no section holds are reported in in_process.coverage.uncovered and the receipt is Diverged (front_cut), never Verified"},"against":{"description":"in-process only: the front along the whole own border against this tag (or ?<index>, a country created in the game), or against each of several tags in one call (own_states narrows it): one plan root per border section, each with its share of the divisions; a tag with no border in the states is named in coverage.no_border","oneOf":[{"type":"string","minLength":3,"maxLength":6},{"type":"array","items":{"type":"string","minLength":3,"maxLength":6},"minItems":1,"maxItems":16}]},"own_states":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"minItems":1,"maxItems":64},"narrow":{"type":"boolean","description":"with own_states (1..12 side by side) and state_id (the state across): the contact of those own states only, by the drag (as from_states), never the game's whole theatre section"},"divisions":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":48,"description":"only these divisions of the army (ids as hoi4_armies lists them) get the new front, as the UI's front drawn with a partial selection: one plan root on the longest piece of the stated line, given exactly them (in process only, else front_divisions_need_in_process); they leave their old orders and the rest of the army keeps its standing orders. Verified when the new order holds exactly them and every old order still stands; the answer's receipt.detail.taken says {taken_from [{order, divisions}], new_order, holds, missing, extra, old_orders_standing, old_orders_gone}. A division not of the army is refused divisions_not_in_army"},"split_by_army":{"type":"boolean","description":"in-process only, an army group's front: split by army as the game's own Shift+click on a group does (split 1): each root gets the group's share of divisions and the game gives every army a sub-front of it, sized by its divisions (binary-read; not yet live-proven). Not for an army, not with divisions"},"host":{"type":"string","minLength":3,"maxLength":6,"description":"in-process only, with against: the country whose side of the border the front stands on (default the player): volunteers hold their host's front against its enemy (a tag, or ?<index> for a country created in the game); own_states then names the host's states"},"parent_order":{"type":"integer","minimum":1,"description":"in-process only: the plan order the new front hangs under (default: the army's one top order)"},"replace_order":{"type":"integer","minimum":1,"description":"in-process only: give this existing front order the new province path instead of adding a front (keeps its id). A front root (a plan root bound to one front section) takes no new path in the game: the pieces of the stated border that no standing root holds get roots of their own instead, the group's divisions shared over its fronts by length and place"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_move","description":"Order an own army to move to the centre of a state with one right click (army card, Find view, right click); a plain move attacks enemy units there. Without province_id (and without divisions) the whole army goes to the state's highest victory point another country controls, else the province another country controls nearest the army (action.province_chosen {province, why}); a state wholly ours keeps the any-province move. Verified by the army's divisions heading for the state or stopping short; use for mopping up, battle plans remain the main tool. With province_id the order goes to that one province (the whole army gathers on it: a strike on one objective); it is sent again while any division neither marches on it nor stands in it. halt:true (no state_id) cancels every march and attack order of the army with the unit panel's halt control (H): the divisions stay where they stand and recover; verified by the divisions no longer marching (hoi4_supply shows each division's heading_province). divisions (with province_id) orders only those divisions of the army, one at a time (each selected from the army's division list, then one right click); the rest keep their orders: a strike sized to what the province feeds, a garrison left behind.","inputSchema":{"type":"object","properties":{"army":{"type":"string"},"halt":{"type":"boolean"},"divisions":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":48,"description":"Division ids as hoi4_armies or hoi4_supply list them; needs province_id"},"hold":{"type":"boolean","description":"with divisions: take the named divisions off their battle-plan orders first (the plan bar's unassign, in process): a standing order (area defence, front) otherwise walks them back when they arrive. The answer's unassigned lists {order, divisions, plan_order_after} (0 = no order); hoi4_army_plan assign puts them back"},"province_id":{"type":"integer","minimum":1,"maximum":29999,"description":"One province of the state to move to (an enemy-held province inside an own state, a port); hoi4_states with the state ID lists each province and its controller"},"state_id":{"type":"integer","minimum":1,"maximum":4095},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_plan","description":"Execute or stop an own army's battle plan with the army card's play or stop button (execute), and set how its battle plans are carried out (mode). Execute is verified by the card's executing state. mode sets the execution mode on the battle plan bar: careful (no attack on heavily fortified provinces, none that lengthens the front), balanced (the game's default) or rush (every province of the plan is attacked: it lengthens the front and can gather an army in one unsupplied province; it suits a weak or broken enemy line and is a plan decision). The army is selected, the bar's execution button opens the three choices, the wanted one is clicked and verified by the three buttons' frames (detail: frames_before, frames_after); the selection is cleared afterwards. Give execute, mode or both: with both the mode is set first (journalled as <request_id>:mode, returned as mode_receipt) and the execute or stop order follows only when the mode is verified. A failure of the mode step names the bar, the window, the rectangles and the frames it found.","inputSchema":{"type":"object","properties":{"army":{"type":"string"},"execute":{"type":"boolean","description":"true executes the plan, false stops it; may be left out only when mode is given"},"mode":{"type":"string","enum":["careful","balanced","rush"],"description":"execution mode of the army's battle plans; alone it only sets the mode"},"clear_orders":{"type":"boolean","description":"true deletes every battle-plan order of the army or army group (the bar's delete button, right click, confirmed); goes alone; verified by no order left"},"delete_order":{"type":"integer","minimum":1,"description":"deletes ONE battle-plan order by its id from the plan read-back (hoi4_armies plan: a front's offensives[].id) by the game's own delete command in process (HOI4_BACKEND=inprocess, family orders); without it the call is refused capability_unavailable before any input (the delete tool's clicks did not remove the order in the game). The front and every other order stay. An id not in the plan is invalid_arguments. Goes alone; verified by the id gone"},"assign":{"type":"object","description":"in-process only (family orders2: the plan bar's assign): divisions onto ONE order of the plan by its id (a front, or an offensive to put them in the attack): the listed division ids, or the count of the army's divisions standing nearest the order's line that it does not hold yet. Goes alone; verified by the order's division count read back","properties":{"order":{"type":"integer","minimum":1},"divisions":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":512},"count":{"type":"integer","minimum":1,"maximum":512}},"required":["order"],"additionalProperties":false},"distribute":{"description":"in-process only (family orders2): the army group's (or army's) divisions over its fronts (plan roots) by each front's weight (weights by front order id, default the front's length in provinces) and by place: each front keeps the divisions standing by it, the rest go to the nearest front with room, at least one per front of weight above 0 while there are as many divisions as such fronts (a front weighed 0 gets none); a front's new divisions go to its one offensive when it has one. The game puts every division of a new front on that front, so a group with two fronts drawn one after the other holds them all on the newest: distribute right after drawing fronts and whenever a front reads 0 divisions. Goes alone; verified by the division counts read back per order","oneOf":[{"type":"boolean"},{"type":"object","properties":{"weights":{"type":"object","additionalProperties":{"type":"number","minimum":0}}},"required":["weights"],"additionalProperties":false}]},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_offensive","description":"Draw an offensive line for an own army that already holds a front line, into a target state: army card, offensive-line drawing (X), one right-button drag across the state, parallel to the army's front, so the whole front advances to it. With province_id (a province of the state, e.g. its victory point) the line runs through that province's depth; without it through the middle of the state. Verified by new battle-plan orders on the army; the receipt's detail.plan reads the army's orders back from the game (the target line's provinces, ends and states). With states the line runs across several states at once, the way the game's AI draws its offensive (its 1939 Poland line: 22 provinces through eight states, one arrow, the whole army group on it). Execute the plan afterwards. An army group is refused army_group_not_army (data: why group_front_not_attachable or group_without_front, group_fronts, army_fronts per army, alternative: the per-army steps); an army without a front order of its own (its army group's front is not its own) is refused army_has_no_front, both before any input: give the army a front with hoi4_army_front first.","inputSchema":{"type":"object","properties":{"army":{"type":"string"},"state_id":{"type":"integer","minimum":1,"maximum":4095},"province_id":{"type":"integer","minimum":1,"maximum":29999,"description":"The objective inside the state: the line is drawn at its depth from the army"},"spearhead":{"type":"boolean","description":"Draw the game's spearhead order (battle-plan bar, Shift+X) instead of an offensive line: it takes the provinces as painted without adjusting, for encirclements and narrow thrusts (armour)"},"target_provinces":{"type":"array","items":{"type":"integer","minimum":1,"maximum":99999},"minItems":1,"maxItems":1024,"description":"in-process only: the exact target line in drawing order; with spearhead:true a new spearhead under parent_order (family orders2), with replace_order the new path of that existing order (family orders); a plain new offensive is still drawn by the stroke"},"parent_order":{"type":"integer","minimum":1},"replace_order":{"type":"integer","minimum":1},"root":{"type":"integer","minimum":1,"description":"An army group only: draw the offensive from this one root front of the group (an order id of its plan). Without it an army group's offensive is drawn from EVERY root front that holds divisions; the answer's detail.roots names each root with its verdict (attached, already_attached, no_divisions, no_order, refused) and line_source"},"states":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"minItems":2,"maxItems":12,"description":"A deep line across these target states side by side (the phase line: e.g. every state along a river across the enemy country): one bending stroke through the states' centres in the order given (list them side by side from one end of the line to the other, e.g. along a river); state_id is then only the state the camera finds first. No province_id."},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","state_id","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_fallback","description":"Draw a fallback line for an own army through own states (a defender's line on rivers, mountains or forts behind the front): army card, fallback-line drawing (C), one right-button stroke across the states at their middle depth, perpendicular to the way to the army. Verified by new battle-plan orders on the army. The army moves to the line when its plan is executed (hoi4_army_plan execute): a defender executes it when the front breaks or goes unfed.","inputSchema":{"type":"object","properties":{"army":{"type":"string"},"states":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"minItems":1,"maxItems":8,"description":"own states the line runs through, side by side"},"provinces":{"type":"array","items":{"type":"integer","minimum":1,"maximum":99999},"minItems":1,"maxItems":1024,"description":"in-process only (family orders2): the fallback line's own provinces in drawing order, posted as one fallback order; states is then the mouse path's line"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","states","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_area_defense","description":"Give an own army an area defence order over own states (the army spreads over them and holds what the order covers): army card, area defence (V), one right-click on each state (Find view first). Verified by new battle-plan orders on the army. Refused before input with no_commander when the army has no general (the game takes battle-plan orders only from a led army). `settings` (the order window's toggles: victory_points, ports, coastlines, airbases, borders, forts, rail, facility) is not yet built: refused with not_yet_built; the game's defaults apply.","inputSchema":{"type":"object","properties":{"army":{"type":"string"},"states":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"minItems":1,"maxItems":8},"settings":{"type":"array","items":{"type":"string","enum":["victory_points","ports","coastlines","airbases","borders","forts","rail","facility"]}},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","states","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_exercise","description":"Start or stop army exercises for own armies: the divisions train toward the game's training maximum and the country earns army experience (doctrines, templates and designs are paid with it), at the cost of extra attrition (equipment) and fuel. Start: the army's card selects it and the battle plan bar's exercise button (btn_exercise) is clicked; stop_at_max (default true) Shift+clicks it so each army stops by itself at the maximum. Stop (on:false): the card's stop-training button. Verified per army by its card: training_marker shown while it exercises, icn_exercise_stop_at_max with the stop at the maximum (hoi4_armies reports both as exercising and exercise_stop_at_max). An army already as asked is left alone. A disabled button (no division that can train, all at the maximum) is refused with exercise_unavailable for that army; the receipt's detail lists every army's card state.","inputSchema":{"type":"object","properties":{"armies":{"type":"array","items":{"type":"string","minLength":1,"maxLength":128},"minItems":1,"maxItems":24},"on":{"type":"boolean"},"stop_at_max":{"type":"boolean","description":"start only: stop each army at the training maximum (default true)"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["armies","on","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_states","description":"States in one memory read (no interface input). A state id as the query answers that one state: owner, controller, victory_points [{province, value, controller}] highest first, and provinces [{province, controller, is_port, coastal, terrain, victory_points, x, z}]. A country tag (e.g. SOV, GER) lists every state it owns or controls: owner, controller, category, live building levels (buildings, factories), for the own country the shared building slots (unlocked, used, queued, free), resources, victory points with who holds them, the factories history/states gives (factories_start, an estimate for another country) and totals. Filter and sort in the same call instead of opening states one by one: owned_only, ids, min_free_slots, building with min_level/max_level (building supply_node or naval_base reads the PROVINCE buildings: each row then carries buildings.<key> = hubs / summed port levels and province_buildings.<key> = {province: level}), resource; sort by free_slots (default), factories, infrastructure, victory_points, level (of building), resource, id or name; limit (default 200) and offset. Large countries are read as fast as small ones: choose the few states to act on from this table, then act. A name (accent-insensitive substring) or one exact ID finds states by name instead. Pure read.","inputSchema":{"type":"object","properties":{"query":{"type":"string"},"ids":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"maxItems":1000},"owned_only":{"type":"boolean"},"min_free_slots":{"type":"integer","minimum":0,"maximum":25},"building":{"type":"string"},"min_level":{"type":"integer","minimum":0},"max_level":{"type":"integer","minimum":0},"resource":{"type":"string"},"sort":{"type":"string","enum":["free_slots","factories","infrastructure","victory_points","level","resource","id","name"]},"limit":{"type":"integer","minimum":0,"maximum":1000},"offset":{"type":"integer","minimum":0}},"required":["query"],"additionalProperties":false}}),
        json!({"name":"hoi4_intel_ledger","description":"Read-only (in-process module, nothing posted, no input, no pause): the intelligence ledger as the player's ledger window shows it, for the given countries: per tag army_estimate {has_intel, divisions_low, divisions_high, ledger_text: \"lo - hi\" or NO_INTEL} from the game's own estimate function (its own noise; never the true count) and intel {civilian, army, navy, air} as fractions 0..1. Use it with the divisions the map shows to bound what is not seen.","inputSchema":{"type":"object","properties":{"tags":{"type":"array","items":{"type":"string","minLength":3,"maxLength":3},"minItems":1,"maxItems":64}},"required":["tags"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
        json!({"name":"hoi4_province_controllers","description":"Read-only (memory, no input, no pause): the controller tag of each given land province, as the map colours show it, and with neighbours:true each province's land neighbours (install map files) and their controllers. unread lists ids whose controller could not be read; no_controller lists ids no country controls (seas, lakes, wasteland). The snapshot's divisions section uses it for the provinces around own divisions.","inputSchema":{"type":"object","properties":{"provinces":{"type":"array","items":{"type":"integer","minimum":1,"maximum":65535},"minItems":1,"maxItems":2048},"neighbours":{"type":"boolean"}},"required":["provinces"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
        json!({"name":"hoi4_reach","description":"Which own divisions can reach a state by land: {state_id} or {state_ids:[..]} (up to 64; memory reads only, no input). Per state: own_border_provinces (provinces we control bordering it), ports [{province, state_id}] (naval bases we control in or next to it) and armies (each army, and the unassigned divisions): division_ids that walk there over own and passage ground nearest first, distance (provinces from the nearest division, the last step being the one into the state), path {distance, states, provinces, crosses [{controller, provinces}]} from that division, land_route. With no such division land_route is false, division_ids empty, distance null and path the shortest land path from the army's nearest division with the ground it crosses that is neither ours nor a passage country's. Passage = faction members, own subjects and countries giving us military access; straits count, impassable borders do not; a province whose controller is unread is never crossed. elapsed_ms states the cost.","inputSchema":{"type":"object","properties":{"state_id":{"type":"integer","minimum":1,"maximum":4095},"state_ids":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"minItems":1,"maxItems":64}},"additionalProperties":false}}),
        json!({"name":"hoi4_wars","description":"Rows of occupied_own_states, threatened_own_states and enemy_held_adjacent_states carry enemy_divisions: the enemy divisions the player's map shows standing in that state (in a province we control or bordering one; never what fog hides; 0 = none seen, null = not read) and enemy_seen_at (the game date). Own land borders, occupied and threatened own states, from state owner/controller, own division positions and state adjacency derived from the install map files (strait crossings of adjacencies.csv count as borders: land units attack over them). Pure read; no lease. Stage B: wars lists the own wars (enemies, allies at war, start date) from war relations; sides, leaders, war score and justification timers are unvalidated; surrender progress (wars[].enemy_surrender_progress and own_surrender_progress, 0..1 of the surrender limit, with _limit and _basis): with the in-process module the war view's own functions give progress and limit (the limit with every modifier, e.g. an idea that lowers it), the formula's values kept beside as _formula and _limit_formula; without the module it comes from the game's own surrender formula over the country's victory points held, its surrender modifiers, the collaboration in the country (_collaboration, 0..1; SURRENDER_LIMIT_REDUCTION_PER_COLLABORATION per point) and the defines (the basis says when collaboration could not be read; not yet compared with the war overview live); with the in-process module, each war row carries the intelligence ledger's own view of that enemy, the game's functions as the ledger calls them (nothing posted): enemy_army_estimate {has_intel, divisions_low, divisions_high, ledger_text: the ledger's 'Total Number of Divisions' range, NO_INTEL below the intel it needs; the game's own noise, never the true count} and own_intel {civilian, army, navy, air} (0..1), own_naval_intel = the navy one; without the module these stay null with enemy_army_estimate_reason; hostility is the war enemies plus the occupation proxy and the optional enemies tags you pass; covered is a heuristic (own divisions stand in the border states), not a front-line-order read. Alerts: own_state_occupied, border_uncovered, threatened_state_undefended. capital_land: own-controlled states the capital reaches over own-controlled land (history capital, else the largest own area); a division elsewhere is overseas (disbanding it loses 75% of its equipment).","inputSchema":{"type":"object","properties":{"enemies":{"type":"array","items":{"type":"string","minLength":3,"maxLength":3},"maxItems":32},"max_states":{"type":"integer","minimum":1,"maximum":1100},"states":{"type":"array","items":{"type":"integer","minimum":1},"maxItems":64,"description":"State ids to look into, e.g. a landing target across the sea: states_seen gives per state the enemy divisions the player's map shows there (by tag and province), visibility seen / partial (a floor) / unknown (no province in view: no count, never the hidden truth)"}},"additionalProperties":false}}),
        json!({"name":"hoi4_province_graph","description":"Land provinces of the given states and the provinces each one touches, from the install's map files (provinces.bmp, definition.csv, history/states): per province its id, its state and its land neighbours; its terrain with the terrain's combat width, support width, attack modifier, movement cost and attrition (common/terrain), whether it is coastal, and the bunker levels its state history sets (forts_in_history: start or the dated block; live levels are not read here); per border (borders[]) the river that draws it (small or large, with the attack penalty of the river defines; touches = a river meets the border only at a point, estimate) and special crossings of adjacencies.csv (sea strait with the sea province, impassable, canal rule); a strait crossing (type sea between two land provinces, no canal rule) is listed as a neighbour with special kind sea. Use it to see which provinces an objective can be attacked from and to find a way over land; who holds a province is in hoi4_states (a state id query lists its provinces with their controllers). Pure read; no lease, no game memory.","inputSchema":{"type":"object","properties":{"states":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"minItems":1,"maxItems":128}},"required":["states"],"additionalProperties":false}}),
        json!({"name":"hoi4_front_plan","description":"War plan for the named enemy tags (a tag, a comma list or an array): per contiguous border the own and enemy border states, ranked attack axes (cheapest route by terrain, infrastructure, urban and bunkers toward the enemy capital and valuable states, with the states along it), holding-line and second-line states for the other fronts, own divisions per front versus what is missing, and concrete hoi4_army_front / hoi4_army_offensive / hoi4_army_plan suggestions with state ids (add request_id and lease_token). Pure read; visible ownership and own division positions only, vanilla map files; no lease.","inputSchema":{"type":"object","properties":{"enemy":{"type":["string","array"],"items":{"type":"string"},"description":"enemy tag(s), e.g. POL or [\"FRA\",\"BEL\"]; any number; left out: every country the player is at war with (each enemy costs one pass over the own border states, no further game read)"},"max_axes":{"type":"integer","minimum":1,"maximum":6}},"additionalProperties":false}}),
        json!({"name":"hoi4_encirclement_candidates","description":"Pockets of enemy-controlled states that taking at most max_gap neck states would cut off: the pocket, the neck, the two pincer arms (own state into neck state), divisions needed and available per arm, value (points, industry, manpower, resources) and a score; sea, impassable states and neutral neighbours count as walls. Pure read; no lease.","inputSchema":{"type":"object","properties":{"enemy":{"type":["string","array"],"items":{"type":"string"},"description":"any number of tags; left out: every country the player is at war with"},"max_gap":{"type":"integer","minimum":0,"maximum":3},"limit":{"type":"integer","minimum":1,"maximum":20},"host":{"type":"string","minLength":3,"maxLength":6,"description":"volunteers: the country whose war we help (a tag, or ?<index> for a country created in the game); its states are the own side the pincers start from"}},"additionalProperties":false}}),
        json!({"name":"hoi4_war_goal_targets","description":"Which enemy-owned states to demand in the peace conference, ranked by points, industry, manpower and resources with tiers (must_take, worth_taking, optional), resource prizes, contiguous blocks, own cores and which states we already occupy. A read, not an action; the conference cost itself is not modelled. No lease.","inputSchema":{"type":"object","properties":{"enemy":{"type":["string","array"],"items":{"type":"string"},"description":"any number of tags; left out: every country the player is at war with"},"limit":{"type":"integer","minimum":1,"maximum":100}},"additionalProperties":false}}),
        json!({"name":"hoi4_events","description":"Open event windows in order (the last is on top) with their title and option texts. Pure read; no lease needed. Each event comes with its full text read from game memory (no screenshot): title, description (markup removed), the leader for leader/operative layouts, and every option text, so the event can be judged from the report alone. option_keys gives, per shown option, the name the event script uses for it (for example my_event.1.b; null when it cannot be told from the event files and the localisation), so a rule or a guide that names an option by its script name finds the right one even when an option is hidden.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        json!({"name":"hoi4_event_choose","description":"Choose an option of an open event by clicking it: `option` is the 0-based index in listed order, or the option's script key as hoi4_events lists it in option_keys (\"germany.14.a\", or just \"a\"), or its shown text (the list order is not the stacking order: single-option windows over it are acknowledged first; a choice window over it is named in event_covered). Verified when exactly that event window closes.","inputSchema":{"type":"object","properties":{"event":{"type":"string"},"option":{"anyOf":[{"type":"integer","minimum":0,"maximum":7},{"type":"string","minLength":1,"maxLength":200}]},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["event","option","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_diplomacy","description":"Open the diplomacy view for a country and list the offered actions with canonical key, enabled state, cost and whether the AI would refuse (changes nothing in the game). Address the country by `country` (three-letter tag such as POL; the view is pointed at one of its states with the Find view) or by `state_id` of one of its states; `countries` (up to 6 tags) lists several. With `action` (a canonical key such as justify_war_goal, declare_war, guarantee, or an exact row name) it previews what the action's dialog shows (the cost, justification time and options the game displays) and then cancels without sending: for justify_war_goal / add_war_goal add `war_goal` (a type from war_goal_types, e.g. Conquer) and `states` (up to 5 names from states_offered) to read the game's cost text for that exact goal. Read the countries and their relations with hoi4_diplomacy_countries. With `catalog:true` and `country` (no view opened, nothing sent): EVERY diplomatic action the game itself has, from the in-process module's scan of the game's action classes plus the content's scripted actions (a mod's actions), each with its key, shape (simple, divisions, war_goal, war_goal_type, division_list, or unsupported:<shape>), the route that sends it (in_process, the view's row by mouse, or not postable yet) and can_do = the game's own check toward that country (the one that enables the view's Send button), asked without sending.","inputSchema":{"type":"object","properties":{"catalog":{"type":"boolean"},"country":{"type":"string","pattern":"^([A-Z0-9]{3}|\\?[0-9]{1,5})$"},"countries":{"type":"array","items":{"type":"string","pattern":"^[A-Z0-9]{3}$"},"maxItems":6},"state_id":{"type":"integer","minimum":1,"maximum":4095},"action":{"type":"string","maxLength":128},"war_goal":{"type":"string","maxLength":128},"states":{"type":"array","items":{"type":"string"},"maxItems":5},"lease_token":{"type":"string"}},"required":["lease_token"],"additionalProperties":false}}),
        railway::tool(),
        json!({"name":"hoi4_army_attack","description":"Front line, offensive line and execute for one army in one call (the same steps as hoi4_army_front, hoi4_army_offensive and hoi4_army_plan execute:true, each verified and journalled as <request_id>:front, :offensive, :execute). Skip a step with front:false (the army already holds a front), offensive:false or execute:false. Stops at the first failing step and says which steps were done.","inputSchema":{"type":"object","properties":{"army":{"type":"string","maxLength":128},"state_id":{"type":"integer","minimum":1,"maximum":4095},"front":{"type":"boolean"},"offensive":{"type":"boolean"},"execute":{"type":"boolean"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","state_id","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_construction_order","description":"Reorder or remove one own construction line with its row buttons in the construction panel: action top (Shift+Click on the up arrow), up, down, bottom or remove (the row's close button). `line` is the 0-based index as hoi4_construction_queue lists the lines; the first lines get the civilian factories (15 per line), so put the supply hub or railway the front needs first. Verified by the line's new position in the own queue (or its absence after remove).","inputSchema":{"type":"object","properties":{"line":{"type":"integer","minimum":0,"maximum":127},"action":{"type":"string","enum":["top","up","down","bottom","remove"]},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["line","action","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_save","description":"Save the running game with the game's own Save dialog (Escape, Save, Save) under the name the game proposes (country and date), overwriting a save of the same name, and verify that a save file was written in the run's userdata/save games. Use it at the end of a campaign segment so the next launch continues exactly from this point (no turns are replayed). The game stays paused if it was paused; a game that was running runs again after the save (resumed:true, resume_route key or module; running is proven by the game hour moving), and if it cannot be restarted the call answers the error left_paused (the file was written; data.left_paused true): never a quiet success. A save never answers an event (not even one-option news): with one of our own event windows open it is refused events_open, naming the events, for the player or the plan's event rules to answer first; another country's window left alone is foreign_event_open. answer_events is accepted and ignored.","inputSchema":{"type":"object","properties":{"answer_events":{"type":"boolean"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_war_risk","description":"Read-only, before justifying or declaring war on `country`: which countries would join that war on its side (its faction, every country guaranteeing it, its overlord and subjects) and which of our borders with them are not held (need a division in every border state and two per state). hoi4_diplomacy_act declare_war refuses with war_would_widen in that case unless accept_widening:true. Memory and map files only; no input.","inputSchema":{"type":"object","properties":{"country":{"type":"string","pattern":"^([A-Z0-9]{3}|\\?[0-9]{1,5})$"}},"required":["country"],"additionalProperties":false}}),
        json!({"name":"hoi4_diplomacy_act","description":"Take ONE diplomatic action toward a country with the ordinary diplomacy view. Address it by `country` (tag, e.g. POL) or `state_id`. `action` is a canonical key (improve_relations, guarantee, revoke_guarantee, non_aggression_pact, ask_military_access, offer_military_access, revoke_military_access, ask_docking_rights, offer_docking_rights, send_attache, invite_to_faction, join_faction, kick_from_faction, call_to_arms, request_licence_production, start_lend_lease, request_lend_lease, send_volunteers, expeditionary_force, return_expeditions, boost_party_popularity, stage_coup, embargo, justify_war_goal, add_war_goal, cancel_war_goal, declare_war, ...) or an exact row name from hoi4_diplomacy. justify_war_goal / add_war_goal also need `war_goal` (type, e.g. Conquer) and 1..5 `states` by name (preview them first with hoi4_diplomacy). declare_war needs `confirm:\"declare_war\"` and a completed war goal; without one the call is refused with war_goal_required and nothing is sent. Typed refusals before any input: action_not_offered (lists the offered rows), action_disabled, war_goal_required, ai_would_refuse (the game's red cross on the row; pass try_anyway:true to send anyway), nothing_to_change, confirmation_required, dialog_unsupported (dialogs that need choices the tool cannot make yet), war_would_widen (declare_war: the target's faction, guarantors or overlord/subjects border us where the border is not held; lists them; accept_widening:true overrides). The receipt is settled from memory by the one relation, war goal, war or faction membership the action can create or remove (see hoi4_diplomacy_state); an AI refusal is a NotApplied receipt. send_volunteers / recall_volunteers carry `army` (the army whose divisions go) and optionally `division_ids` within it, and go through the in-process module's diplomacy family (the view's own action; HOI4_BACKEND=inprocess until S25-VOLUNTEERS): the game's own check decides (volunteer cap, divisions required, recall lock, war and ideology gates; refused_by_game posts nothing). Air volunteers are a rebase of wings to the receiver's air base (hoi4_air_rebase), asked for with the land send (air:true ticks the dialog's Send Air Volunteers box). Any other key that hoi4_diplomacy catalog:true lists with route in_process (a game action class with no view row the tool reads: air_base_access, offer_air_base_access, naval_blockade, peace_proposal, reduce_autonomy, increase_autonomy, request_access_to_license_production, cancel_licensed_production, or one a later game adds) takes `country` only and goes through the module's diplomacy2 family (HOI4_BACKEND=inprocess until S27-DIPLOMACY-ANY); a key whose shape the module cannot build is refused dialog_unsupported and nothing is sent. justify_war_goal may instead carry `war_goal_key` (the game's own key from common/wargoals, e.g. take_state, annex_everything, topple_government) and `state_ids` (the states a take-state goal names; none for a goal on the whole country): the module's diplomacy2 family then builds the justification by the action's own constructor and the game's own check decides (HOI4_BACKEND=inprocess until S27-DIPLOMACY-ANY). expeditionary_force with `army` (and optionally `division_ids`) goes the same way as send_volunteers, through the diplomacy2 family. request_licence_production with `equipment` (1..16 of the licensor's design names or equipment type keys, as the licence dialog lists the licensor's designs; a type key picks its newest design) and call_to_arms / join_allies with `enemy` (the tag whose war the ally is called into or joins) go through the diplomacy2 family too (HOI4_BACKEND=inprocess until their live step passes): the game's own check decides. start_lend_lease with `lend_lease` (1..16 rows of {equipment: one of our design names or an equipment type key, amount, per: month (whole units each month, the default), share (a percentage of our production of it) or once (whole units once)}) fills the lend-lease dialog's rows and goes through the module's diplomacy family (HOI4_BACKEND=inprocess until its live step passes): the game's own check decides (stock, relations); fuel rows are not built. action faction_goal sets a goal of our faction (we lead it): `faction_goal` is the goal's key or localised name from common/factions/goals (so mods work; list:true lists key, name, category, group and available (the game's own check for setting it now, asked through the faction family without posting; null without it), available goals first, and changes nothing); action become_spymaster makes us the faction's spymaster. Both go only through the in-process module's faction family (no mouse path; HOI4_BACKEND=inprocess until S32-FACTION): the game's own check decides (a faction, the goal available to it, a free slot of its category, the initiative; an empty spymaster slot), refused_by_game_check posts nothing and is the reply (never action_unconfirmed); faction_goal_unknown names the closest keys; goal_in_list is the module's read-back of the faction's goal list. action faction_intel_slot puts one of our political advisors into a slot of the faction's intelligence: `intel_slot` (spymaster, head_of_cryptology, head_of_counter_intelligence, head_of_operations) and `advisor` (the character's key; only a political advisor with a trait the defines list in FACTION_INTELLIGENCE_ALLOWED_ADVISOR_TRAIT, from the game files, so mods work; list:true lists them, advisor_not_allowed otherwise); action faction_program adds our special project `facility` (its id from hoi4_special_projects) to the faction's joint research; action faction_attach_scientist attaches our `scientist` (character id) to our joint research `facility`. These go only through the module's faction2 family (no mouse path; HOI4_BACKEND=inprocess until S36-FACTION2): the game's own check decides (a faction, the slot free or ours, the faction initiative), refused_by_game_check posts nothing; read_back is the module's read of the slot record or the joint research list.","inputSchema":{"type":"object","properties":{"faction_goal":{"type":"string","maxLength":128},"list":{"type":"boolean"},"intel_slot":{"type":"string","enum":["spymaster","head_of_cryptology","head_of_counter_intelligence","head_of_operations"]},"advisor":{"type":"string","pattern":"^[A-Za-z0-9_]{1,63}$"},"facility":{"type":"integer","minimum":0},"scientist":{"type":"integer","minimum":0},"country":{"type":"string","pattern":"^([A-Z0-9]{3}|\\?[0-9]{1,5})$"},"equipment":{"type":"array","items":{"type":"string","minLength":1,"maxLength":128},"minItems":1,"maxItems":16},"lend_lease":{"type":"array","items":{"type":"object","properties":{"equipment":{"type":"string","minLength":1,"maxLength":128},"amount":{"type":"number","exclusiveMinimum":0},"per":{"type":"string","enum":["month","share","once"]}},"required":["equipment","amount"],"additionalProperties":false},"minItems":1,"maxItems":16},"enemy":{"type":"string","pattern":"^([A-Z0-9]{3}|\\?[0-9]{1,5})$"},"army":{"type":"string"},"air":{"type":"boolean","description":"send_volunteers: tick the send dialog's Send Air Volunteers box (the permission to rebase our air wings to the receiver's bases; the wings then go with hoi4_air_rebase host). In-process only: the box is the byte the action's own serializer writes, found per build by the module's scan (air_off); without it on this build the send is refused and nothing is posted"},"division_ids":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":64},"state_id":{"type":"integer","minimum":1,"maximum":4095},"action":{"type":"string"},"war_goal":{"type":"string"},"war_goal_key":{"type":"string","pattern":"^[A-Za-z0-9_]{1,39}$"},"state_ids":{"type":"array","items":{"type":"integer","minimum":1,"maximum":100000},"maxItems":64},"states":{"type":"array","items":{"type":"string"},"maxItems":5},"try_anyway":{"type":"boolean"},"accept_widening":{"type":"boolean"},"confirm":{"type":"string"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["action","request_id","lease_token"],"additionalProperties":false}}),
        commanders::tool(),
        supply::tool(),
        template_get::tool(),
        legibility_tool::tool(),
        template_edit::create_tool(),
        template_edit::edit_tool(),
        template_edit::rename_tool(),
        template_edit::delete_tool(),
        template_edit::options_tool(),
        design_edit::options_tool(),
        design_edit::create_tool(),
        design_edit::obsolete_tool(),
        design_edit::set_production_tool(),
        special_projects::tool(),
        special_projects::panel_tool(),
        special_projects::assign_tool(),
        special_projects::stop_tool(),
        special_projects::unassign_tool(),
        special_projects::recruit_tool(),
        doctrine_act::tool(),
        json!({"name":"hoi4_army_commander","description":"Assign a general (by the full name hoi4_commanders lists, a part of it that names one commander only such as the surname, or the character id) to an own army, or a field marshal to an own army group (use the army group's name), from the panel's commander list. Verified when the army's commander is that general. Refused before any click with army_unknown (lists valid armies/groups), unknown_commander (5 closest names) or commander_unavailable (already leads another army/group; pass reassign: true to move them).","inputSchema":{"type":"object","properties":{"army":{"type":"string"},"general":{"type":"string"},"reassign":{"type":"boolean"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","general","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_air_wings","description":"Own air wings with air base, assigned region and missions, from the Air Forces Overview (opens it). Changes nothing in the game.","inputSchema":{"type":"object","properties":{"lease_token":{"type":"string"}},"required":["lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_air_mission","description":"Give an own air wing (exact name) a mission over a strategic air region with the game's ordinary controls: wing row of the Air Forces Overview (L), the mission button, the Find view centres `state_id` (any state inside the wanted region) and a right click assigns. Pass `region` (region id or display name, e.g. 'Eastern Germany') instead of or with `state_id`: the state is then chosen from the game's files and the result is verified to be that region; a sea region (no state in it, e.g. 'English Channel') is reached by centring the nearest state and clicking the region's own sea provinces on screen. Missions: air_superiority, cas, interception, strategic_bombing, naval_strike, kamikaze, port_strike, logistics_strike, air_supply, training, naval_mines, naval_minesweeping, recon, naval_patrol. Typed refusals before input: wing_unknown, wing_ambiguous, invalid_arguments (unknown mission), region_unknown, region_state_mismatch; the game's own disabling (mission not offered / needs more planes) surfaces as invalid_target. Verified from the wing's mission mask and region id in memory (hoi4_air). No percent or intensity control exists in the game's air UI; aggressiveness and day/night are per-wing cycle buttons not driven by this tool. Training needs neither state_id nor region (the first wing's own base state stands in). The answer carries reach: the region (region_id, region_name), per named wing its base_state, range_km, coverage (share of the region in range), nearest_km and full_cover_km, the lists in_range / out_of_range / range_unknown, and rebase_to: own air bases (state_id, level, free, nearest_km, full_cover_km, covers: the out-of-range wings that would reach from there) for hoi4_air_rebase. When no named wing reaches the region it answers region_out_of_range with that reach as data, nothing sent.","inputSchema":{"type":"object","properties":{"wing":{"type":"string","maxLength":128},"wings":{"type":"array","items":{"type":"string","maxLength":128},"minItems":1,"maxItems":24,"description":"Several wings (instead of wing) given the same mission over the same region in one input sequence: selected together in the overview (a click, then Shift+clicks), one mission click, one region click; a wing the selection does not take is ordered alone. The receipt is Verified when all fly it, Diverged when some do (detail.wings names each, result.failed says why)"},"mission":{"type":"string"},"state_id":{"type":"integer","minimum":1,"maximum":4095},"region":{"anyOf":[{"type":"string","maxLength":96},{"type":"integer","minimum":1,"maximum":4095}]},"bulk":{"type":"boolean","description":"With wings: the bases whose every wing is listed are ordered by one click on the base circle (it selects all its wings), one mission or rebase order for all, read back at the end; the other wings and any the base order missed take the single path in the same call. Off until its live probe passes."},"no_mouse":{"type":"boolean","description":"When the in-process module takes the order and hands it back (its own refusal or no answer), end with mouse_declined instead of driving the mouse (the executor sets it in war turns); without the module the mouse path runs as usual"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["mission","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_air_rebase","description":"Rebase one own air wing to the air base of a state with ordinary input: strategic air map (F3), the wing's row of the Air Forces Overview, the Find view centres `state_id`, the base's circle is located from the game's own map icon objects and right clicked. The wing flies a transfer (status 'To <base>'); verified from the wing's transfer destination in memory (hoi4_air `transfer_to_base_id`), the base id changes on arrival. Typed refusals before any input: wing_unknown, wing_ambiguous, air_base_unknown (state without an own air base; lists own base states), nothing_to_change (already based or already flying there), air_base_full (capacity minus wings stationed or incoming). The game set no range limit on a transfer in the test (a 570 km fighter wing was accepted 207 map units away); if it refuses anyway the tool reports rebase_refused. Map mode is restored afterwards.","inputSchema":{"type":"object","properties":{"wings":{"type":"array","items":{"type":"string","maxLength":128},"minItems":1,"maxItems":24,"description":"Several wings (instead of wing) to the same base in one call: one air mode, each selected and right-clicked onto the base in turn (the camera stays on the base). Verified when all transfer, Diverged when some do (detail.wings, result.failed)"},"wing":{"type":"string","maxLength":128},"state_id":{"type":"integer","minimum":1,"maximum":4095},"host":{"type":"string","maxLength":8,"description":"Air volunteers: the country tag (or ?<index>) whose air base in state_id the wings go to; the game's own check decides (its air-volunteer permission, asked by the send-volunteers dialog's 'Send Air Volunteers' box, and its wing cap). Without host only own bases are destinations"},"bulk":{"type":"boolean","description":"With wings: the bases whose every wing is listed are ordered by one click on the base circle (it selects all its wings), one mission or rebase order for all, read back at the end; the other wings and any the base order missed take the single path in the same call. Off until its live probe passes."},"no_mouse":{"type":"boolean","description":"When the in-process module takes the order and hands it back (its own refusal or no answer), end with mouse_declined instead of driving the mouse (the executor sets it in war turns); without the module the mouse path runs as usual"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["state_id","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_air_wing_create","description":"Found a new air wing from reserve aircraft at an own air base: strategic air map, Find view centres `state_id`, left click on the base circle, the N shortcut ('Add new Air Wing'), the reserve row of `aircraft` (variant name such as 'Ju 86' or class name such as 'Inter-War Fighter', case-insensitive) moves up to 100 planes of that variant into the wing (the game's own limit per click), Ok. Reserve aircraft come from production or from disbanding a wing. Typed refusals: air_base_unknown, air_base_full (before input); no_reserve_aircraft (the game refuses the window when the reserve is empty), aircraft_not_in_reserve (lists what is in reserve), aircraft_ambiguous, create_unavailable (Ok disabled, e.g. no manpower) while driving; nothing is created in those cases. Verified from the new wing's name appearing at that base in memory (hoi4_air). The wing gets the game's default name and 'Deploying from Reserves' status.","inputSchema":{"type":"object","properties":{"state_id":{"type":"integer","minimum":1,"maximum":4095},"aircraft":{"type":"string","maxLength":96},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["state_id","aircraft","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_air_wing_disband","description":"Disband one own air wing (row of the Air Forces Overview, toolbar Disband, OK of the confirmation); all its equipment returns to the reserve. Typed refusals before input: wing_unknown, wing_ambiguous; disband_unavailable if the game disables the button. Verified from the wing's absence in memory (hoi4_air).","inputSchema":{"type":"object","properties":{"wing":{"type":"string","maxLength":128},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["wing","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_air_wing_split","description":"Split one own air wing in two halves with the toolbar's Split button (shortcut D) after selecting it in the Air Forces Overview: the original keeps half of its aircraft, a new wing of the same type, base and orders takes the rest and gets the game's default name. Typed refusals before input: wing_unknown, wing_ambiguous, wing_in_transfer, nothing_to_change (fewer than 2 aircraft); split_unavailable if the game disables the button. Verified from memory: one more wing at the base and fewer aircraft in the original. This and hoi4_air_wing_create (up to 100 aircraft per click) are the ways to size wings; hoi4_air_wing_merge joins them again.","inputSchema":{"type":"object","properties":{"wing":{"type":"string","maxLength":128},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["wing","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_air_wing_merge","description":"Merge own air wings of one aircraft type at one air base with the toolbar's Merge button. The game's map stack and merge work on every wing of that type at the base, so `wing` is joined with all others of its type there; give `with` to name the single expected partner (refused with merge_group_larger when more than two wings of the type are there). The first wing is selected through its Air Forces Overview row, the stack item of the type beside the base circle joins with a Shift click, the game's selection array decides that exactly the group is selected, then Merge; the first wing survives with the aircraft (a wing holds at most 100: merging 40+80+40 bombers left wings of 100 and 60). Typed refusals before input: wing_unknown, wing_ambiguous, invalid_arguments (same wing twice), merge_different_base, merge_different_type, no_merge_partner, merge_group_larger, wing_in_transfer; merge_unavailable if the game disables the button, selection_lost if the group could not be selected (nothing is merged then). Verified from memory: fewer wings of the group left holding all their aircraft.","inputSchema":{"type":"object","properties":{"wing":{"type":"string","maxLength":128},"with":{"type":"string","maxLength":128},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["wing","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_air_hold","description":"Stop an own air wing's mission (the toolbar's Hold Air Wings button, shortcut H): the wing keeps its base and stands by (its panel row reads 'Standing by', the Air Forces Overview's Area column empties); its assigned region is cleared, the last mission selection stays in memory. A wing on training (pilot exercises, which has no region) is stopped by its training button instead, verified by the training bit leaving its mission mask. Typed refusals before input: wing_unknown, wing_ambiguous, nothing_to_change (already standing by); hold_unavailable if the game disables the button. Verified from the wing's assigned region pointer in memory.","inputSchema":{"type":"object","properties":{"wing":{"type":"string","maxLength":128},"no_mouse":{"type":"boolean","description":"When the in-process module takes the order and hands it back (its own refusal or no answer), end with mouse_declined instead of driving the mouse (the executor sets it in war turns); without the module the mouse path runs as usual"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["wing","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_air_attach","description":"Attach own air wings to an army the game's way: each wing is selected alone (its Air Forces Overview row) and the army's card is right-clicked (\"Right-Click to attach Airwings to Army\"). An attached wing flies for that army's battles and follows it. Fighters and close air support attach; naval and strategic bombers and wings in pilot exercises cannot. Read back from memory: the wing's attached-army link must name the army's object after the click (a wing already linked to it is left alone, already:true); the result lists per wing attached and ms. Attaching to another army moves the wing. A wing loaded attached from a save may read unlinked and is then attached again. Refused before input: an unknown army.","inputSchema":{"type":"object","properties":{"wings":{"type":"array","items":{"type":"string","maxLength":128},"minItems":1,"maxItems":24},"army":{"type":"string","maxLength":128},"no_mouse":{"type":"boolean","description":"When the in-process module takes the order and hands it back (its own refusal or no answer), end with mouse_declined instead of driving the mouse (the executor sets it in war turns); without the module the mouse path runs as usual"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["wings","army","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_air_region_probe","description":"What the player's air map shows for one strategic air region: Find view centres `state_id`, a left click on the region opens the game's region window, which is read (region name, active aircraft by type for us and the enemy: fighters, bombers, close air support, anti-air guns; detection and efficiency percentages) and closed again; `region` (id or display name) instead of `state_id` picks a state inside it from the game files. Adds enemy_air_superiority_estimate: the enemy's share of the active fighters weighted by each side's efficiency shown (theirs / (ours + theirs)), null with no fighter on either side; an estimate from what the window shows, not the game's own superiority figure (not located in memory). Orders nothing; moves the cursor and clicks, so it needs the input lease. Only what the air map displays; no hidden enemy information.","inputSchema":{"type":"object","properties":{"state_id":{"type":"integer","minimum":1,"maximum":4095},"region":{"anyOf":[{"type":"string","maxLength":96},{"type":"integer","minimum":1,"maximum":4095}]},"lease_token":{"type":"string"}},"required":["lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_air_regions","description":"Own wings and air bases grouped by strategic air region, read from memory and the game's map files (no input, never pauses): per region its name, own wings assigned (aircraft, type, missions, base state), aircraft total and the own air bases inside with capacity, aircraft stationed and free capacity; plus the wings that have no region. Enemy presence is not in memory: use hoi4_air_region_probe for the regions that matter. regions[].enemy_air_superiority is not yet built: always null with enemy_air_superiority_reason.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        json!({"name":"hoi4_army_group_create","description":"Group two or more own armies into a new army group (army cards with Shift, then the new-army-group card). Give it a field marshal with hoi4_army_commander using the army group's name. Verified when all the armies belong to one new army group. With group (the name of an existing own army group) the listed armies (one or more) join that group instead, by the game's own assign command (in-process family units; refused without it); verified when every listed army has that group as parent.","inputSchema":{"type":"object","properties":{"armies":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":12},"group":{"type":"string","description":"an existing own army group the armies join (in process only)"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["armies","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_rename","description":"Rename an own army with the game's own control: the army's card selects it, its badge's name box takes a click, the old name is erased and the new one typed key by key (each key verified in the box), then Return. Verified when the army carries the new name. `army` may be the army's name or its plan role (army_layout name_hint). `division` (a division id from hoi4_armies) names the army that holds it: required when two own armies share `army`'s name. Refused before input with army_unknown, army_ambiguous (two armies carry `army`'s name and no division says which), name_taken (another army or army group has it) or name_not_typable (letters, digits, space and - _ . , / ' ( ), at most 20 characters: the game keeps no more).","inputSchema":{"type":"object","properties":{"army":{"type":"string","maxLength":128},"name":{"type":"string","minLength":1,"maxLength":20},"division":{"type":"string","maxLength":32},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","name","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_motorization","description":"Set an army's supply motorization: 0 none, 1 partial, 2 full. The supply hubs the army draws from then use trucks (about 40 per level per hub) to carry supply much farther into roadless land; it costs trucks from the stockpile (keep truck production running) and fuels nothing. With the game's ordinary control: the army's card selects it, then the motorization button on its badge is clicked until the level is reached, each click verified from memory. Read the current level in hoi4_armies (motorization). Refused before input with army_unknown or invalid_arguments.","inputSchema":{"type":"object","properties":{"army":{"type":"string","maxLength":128},"level":{"type":"integer","minimum":0,"maximum":2},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","level","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_division_disband","description":"Disband own divisions of one army (the division list's delete button; their equipment and manpower go back to the pool). Use it to cut useless divisions that only eat equipment, manpower and supply: tiny starting divisions (2-4 battalions), cavalry or irregulars a strong player would not keep, once the army has enough good divisions. `divisions` are ids as hoi4_armies / hoi4_supply list them; listing every division of the army disbands the whole army in one press. Each division is verified gone. Refused before input when a division is not in that army.","inputSchema":{"type":"object","properties":{"army":{"type":"string","maxLength":128},"divisions":{"type":"array","items":{"type":"string","maxLength":32},"minItems":1,"maxItems":24},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","divisions","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_map_mode","description":"Switch the map mode with the game's own F-key shortcut, as a human checks the map: political (F1, default; armies and fronts), naval (F2), air (F3, air regions and superiority), supply (F4), terrain (F5), resistance (F6), compliance (F7), resources (F8), air_raids (F9), factions (F10). A view change only (no game state changes, nothing to read back): switch to political again before giving army orders. Look at a mode when its domain matters: supply before an offensive, resistance and compliance for occupied states, air for superiority, naval for sea lanes.","inputSchema":{"type":"object","properties":{"mode":{"type":"string","enum":["political","naval","air","supply","terrain","resistance","compliance","resources","air_raids","factions"]},"lease_token":{"type":"string"}},"required":["mode","lease_token"],"additionalProperties":false}}),
        daynight::tool(),
        camera::tool(),
        json!({"name":"hoi4_army_detach","description":"Move chosen divisions out of an army: `divisions` are ids as hoi4_armies / hoi4_supply list them (hoi4_supply shows each division's template, equipment fill, strength and supply, so you can pick weak or strong ones). Without `into` they form one new army; with `into` they join that own army. Uses the game's controls one division at a time (the army's card, the division's row in its list, then the new-army card or a right click on the target's card), each move verified from division membership. Use it to pull weak units (irregulars, cavalry, low equipment) out of a strike army into a rear army, or to send fresh divisions forward. Refused before input when a division is not in the army, or when the army would be emptied without `into` (use hoi4_army_merge); with `into` in process the last divisions may leave and the game drops the empty army (D17: the return of a temporary containment army's divisions to their home army). A new army (no `into`) stands outside any army group, with no commander. The receipt's detail: now_in per division, joined (the army they all joined), source_left (divisions left in the source) and source_gone (true when the game dropped it). Without `army`: the divisions stand outside any army (fresh from training, hoi4_armies unassigned) and join `into` by one command (in-process units family only; refused with capability_unavailable without it, invalid_target for a division inside an army).","inputSchema":{"type":"object","properties":{"army":{"type":"string","maxLength":128},"divisions":{"type":"array","items":{"type":"string","maxLength":32},"minItems":1,"maxItems":18},"into":{"type":"string","maxLength":128},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["divisions","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_merge","description":"Move every division of army `source` into army `target` with the game's own controls: a left click on the source's card selects exactly its divisions, a right click on the target's card transfers them (the empty source army disappears). Use it to fold many small armies into a few full ones (24 divisions each, one general each). Refused before input when either army is unknown, they are the same, or the merged army would exceed 24 divisions (split first). Verified from division membership.","inputSchema":{"type":"object","properties":{"source":{"type":"string"},"target":{"type":"string"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["source","target","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_gather","description":"Put EVERY own division that is outside an army into one army, wherever the divisions stand, with the game's own controls: Shift+click on the unassigned-divisions alert selects all of them (the alert's tooltip), a right click on the army's card assigns them (army), or a click on the new-army card makes one new army of them (no army). No state is opened and the camera does not travel: the cost is the same for 3 divisions or 300. Refused before input with no_unassigned, no_such_army, army_full (the army would pass max, default 24: name another army or leave army out and split afterwards) or gui_target_unavailable (the game shows the alert some days after a division is left outside an army). Verified from division membership.","inputSchema":{"type":"object","properties":{"army":{"type":"string","maxLength":128},"max":{"type":"integer","minimum":1,"maximum":1000},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_split","description":"Split the first N divisions (list order, N 1..19) of an own army into a new army: the army's card, the panel's first row, Shift on row N, then the new-army card. Use it to bring an oversized army (more than 24 divisions) under its general's cap. Verified by a new army holding exactly those divisions.","inputSchema":{"type":"object","properties":{"army":{"type":"string"},"count":{"type":"integer","minimum":1,"maximum":19},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["army","count","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_state_slots","description":"Free shared building slots of own states (unlocked, used, queued, free) from one memory read, no interface input; up to 12 states per call. For many states use hoi4_states with the own tag and min_free_slots / sort free_slots instead. view:true opens each state's view (Find view, one click) and reads the slot text the game shows: slow, only to check a doubtful count.","inputSchema":{"type":"object","properties":{"state_ids":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"minItems":1,"maxItems":12},"view":{"type":"boolean"},"lease_token":{"type":"string"}},"required":["state_ids","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_create","description":"(optional absorb_existing: true folds armies standing there into the new one) Create one army from the unassigned own divisions standing in a state with ONE selection: the camera frames them once (the Find view only when they are not on screen, then one zoom-out swoop at most), one box around all of them (one click per stack when another army stands among them) selects them, read back from memory (a division of another army refuses the action before the card is clicked; missed stacks get one Shift+click round), then the new-army card. Verified by a new army in memory; returns its divisions. Refused before any input with already_in_army (every own division in that state belongs to a named army; use absorb_existing or hoi4_army_split) or no_own_divisions (none stand there per hoi4_armies); input_readback_failed after the click makes no claim about the cause.","inputSchema":{"type":"object","properties":{"state_id":{"type":"integer","minimum":1,"maximum":4095},"absorb_existing":{"type":"boolean"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["state_id","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_assign_plan","description":"Pure read: where the unassigned divisions standing in a state would go (into the standing army with the most room under 24, or the named one; a new army when none stands there), how many, the overflow and the split needed afterwards. Typed refusals: no_unassigned_here, no_such_army, target_not_in_state, army_full.","inputSchema":{"type":"object","properties":{"state_id":{"type":"integer","minimum":1,"maximum":4095},"army":{"type":"string","maxLength":128}},"required":["state_id"],"additionalProperties":false}}),
        json!({"name":"hoi4_army_assign","description":"Fold the unassigned divisions standing in a state into an existing army there without disturbing other armies, or create a new army when none stands there. Same refusals as hoi4_army_assign_plan, all before any input. Folding into a standing army uses the game's own control (box-select the divisions, RIGHT-click the army's card); it refuses with selection_mismatch, before the click, when the box also took divisions of another army. Without an army it picks the army standing in the same provinces as the unassigned divisions (hoi4_armies unassigned_by_state shared_with): a stack shared with an army can only go to that army; a refused selection names those armies. Creating a new army uses the verified new-army path.","inputSchema":{"type":"object","properties":{"state_id":{"type":"integer","minimum":1,"maximum":4095},"army":{"type":"string","maxLength":128},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["state_id","request_id","lease_token"],"additionalProperties":false}}),
        json!({"name":"hoi4_time","description":"Set desired pause or internal speed 0..4 (the game's speeds 1 to 5: 2 is the game's speed 3) with ordinary keys (Space, keypad +/-) sent only while the owned game window is front-most, each verified by fresh memory readback. Supply exactly one target and a stable request_id; uncertain dispatches are never replayed. Without paused and speed ({}) it is a plain read of date, paused and speed in every backend (no request_id needed).","inputSchema":{"type":"object","properties":{"paused":{"type":"boolean"},"speed":{"type":"integer","minimum":0,"maximum":4},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":[],"additionalProperties":false}}),
    ])
    .chain(fleetops::tools())
    .chain(std::iter::once(invasion::tool()))
    .chain(std::iter::once(weather::tool()))
    .chain(std::iter::once(abilities::tool()))
    .chain(raids::tools())
    .chain(typed::tools())
    .chain(landspec::tools())
    .chain(navair::tools())
    .chain(faction::tools())
    .chain(agency_act::tools())
    .chain(operation_act::tools())
    .chain(mio_act::tools())
    .chain(leader_act::tools())
    .chain(learn_tools::tools())
    .chain(std::iter::once(doctrine_act::officer_tool()))
    .chain(std::iter::once(army_hq::tool()))
    .chain(std::iter::once(invasion_gates::tool()))
    .chain(std::iter::once(pockets::tool()))
    .chain(std::iter::once(officer_state::tool()))
    .chain(std::iter::once(inproc_decisions::tool()))
    .chain(std::iter::once(defines_read::tool()))
    .collect()
}

/// A battle-plan order's verdict from fresh reads of its army and its noted expectation (plan_judge): no input
/// controller, no tool, the baseline from before the post.
fn plan_look(process: &dyn Process, e: &Value) -> Result<journal::Outcome> {
    let army = e["army"].as_str().unwrap_or_default();
    let plan = || {
        ui::read(process, |r, i| {
            armies::orders::of_named(r, i, army, &Default::default())
        })
        .map(Value::from)
    };
    let nodes = || ui::read(process, |r, i| armies::plan_nodes(r, i, army));
    Ok(match e["tool"].as_str().unwrap_or_default() {
        "army_offensive" => offensive_verdict(e, nodes()?, &plan()?, false),
        "army_front" => {
            let now = ui::read(process, |r, i| armies::top_order_ids(r, i, army))?;
            let line = match front_set_path(e) {
                Some((order, _)) => ui::read(process, |r, i| {
                    let g = armies::group_address(r, i, army)?;
                    armies::orders::group_orders(r, i, g)
                })
                .map(|nodes| inproc_orders::order_line(&nodes, order))?,
                None => None,
            };
            front_verdict(e, &now, &plan()?, line.as_deref())
        }
        "army_fallback" | "army_area_defense" => {
            let now = nodes()?;
            let held = if e["fallback"] == json!(true) {
                None
            } else {
                Some(
                    inproc_holds::standing_area(&armies::armies(process)?, army)
                        .map(|(_, h)| h)
                        .unwrap_or_default(),
                )
            };
            plan_judge::area_or_fallback(e, now, held.as_deref())
        }
        "army_create" => {
            let before: settle::Roster = serde_json::from_value(e["roster"].clone())
                .map_err(|_| Error::new("read_failed", "the noted roster does not parse"))?;
            let now = settle::Roster::from_view(&armies::armies(process)?);
            let new: Vec<String> = now.new_names(&before).into_iter().cloned().collect();
            settle::army_create(&before, &now).outcome(json!({"new_armies": new}))
        }
        "army_plan_delete" => {
            plan_judge::deleted(e, &ui::read(process, |r, i| armies::order_ids(r, i, army))?)
        }
        "army_plan_clear" => {
            let kinds =
                ui::read(process, |r, i| armies::orders_left(r, i, army)).unwrap_or_default();
            plan_judge::cleared(e, nodes()?, json!(kinds))
        }
        "army_plan_execute" => {
            let run = e["run"] == json!(true);
            // the order tree in memory, not the card's animation (a hidden card read false under a running plan)
            let now = ui::read(process, |r, i| armies::orders_executing(r, i, army))?;
            let unexecuted = if now == run && run {
                ui::read(process, |r, i| armies::unexecuted_orders(r, i, army))?
            } else {
                Vec::new()
            };
            let (unexecuted, empty) = split_unexecuted(unexecuted);
            let mut detail = plan_detail(army, now, &unexecuted, &empty);
            if let Ok(p) = plan() {
                detail["roots"] = json!(armies::roots_executing(&p));
            }
            if now == run && unexecuted.is_empty() {
                journal::Outcome::Reached(detail)
            } else {
                journal::Outcome::Unchanged(detail)
            }
        }
        "army_plan_assign" => {
            let want = plan_judge::sets_of(&e["want"]);
            let moved: std::collections::BTreeSet<u64> = e["moved"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .collect();
            let now = ui::read(process, |r, i| armies::order_division_set(r, i, army))?;
            let counts = ui::read(process, |r, i| armies::order_divisions(r, i, army))?;
            let named: Vec<String> = e["named"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|d| d.as_str().map(str::to_string))
                .collect();
            let was: Option<BTreeMap<String, Option<String>>> =
                serde_json::from_value(e["armies_before"].clone())
                    .ok()
                    .flatten();
            let army_changed = was.as_ref().and_then(|b| {
                ui::read(process, |r, i| armies::division_army_names(r, i, &named))
                    .ok()
                    .map(|a| armies::army_changes(b, &a))
            });
            let (verdict, short) = readback::assigned(&want, &moved, &now, false);
            let detail = json!({"army": army, "divisions_per_order": serde_json::to_value(&counts).unwrap_or_default(),
                "wanted": want.iter().map(|(o, s)| (o.to_string(), s.len())).collect::<BTreeMap<_, _>>(),
                "short": short, "army_changed": army_changed});
            verdict.map_or(journal::Outcome::Unknown, |v| v.outcome(detail))
        }
        _ => journal::Outcome::Unknown,
    })
}

impl MacClock {
    /// The verdict of a `Posted` order from its noted expectation (inproc_moves::judge for moves),
    /// in a Judge or Final look (crate::image::VerdictMode); None = the tool settles it itself.
    fn judge_noted(&self, process: &dyn Process, arguments: &Value) -> Option<Result<Value>> {
        use crate::image::VerdictMode;
        let mode = crate::image::verdict_mode();
        if !matches!(
            mode,
            VerdictMode::Early | VerdictMode::Judge | VerdictMode::Final
        ) {
            return None;
        }
        let id = arguments.get("request_id").and_then(Value::as_str)?;
        let expect = self.receipts.posted(id)?.detail.get("expect").cloned()?;
        if expect["kind"] == membership_judge::EXPECT_KIND {
            // a units order: each division's army from the module's membership (or one walk), never the tool
            // one membership read per round of looks at a batch's orders (crate::image::with_kept_reads)
            let read = || {
                let pre = inproc_armies::prefetch(crate::game::date_raw(process).ok());
                ui::read(process, |r, i| armies::membership_names(r, i, pre.as_ref()))
            };
            let outcome = match crate::image::batch_kept("look.membership", read) {
                Ok((now, sizes)) => {
                    membership_judge::judge(&expect, &now, &sizes, mode != VerdictMode::Early)
                }
                Err(_) => journal::Outcome::Unknown,
            };
            return Some(
                self.receipts
                    .judge_posted(id, outcome, mode == VerdictMode::Final)
                    .map(|r| json!({"receipt": r})),
            );
        }
        if expect["kind"] == membership_judge::GROUP_KIND {
            // an army-group order: the armies' groups from one armies read, never the tool (whose look would take
            // its baseline from the state after the order)
            let outcome = match armies::armies(process) {
                Ok(view) => {
                    let now = settle::Roster::from_view(&view);
                    membership_judge::judge_group(
                        &expect,
                        now.parents(),
                        now.group_names(),
                        mode != VerdictMode::Early,
                    )
                }
                Err(_) => journal::Outcome::Unknown,
            };
            return Some(
                self.receipts
                    .judge_posted(id, outcome, mode == VerdictMode::Final)
                    .map(|r| json!({"receipt": r})),
            );
        }
        if expect["kind"] == plan_judge::KIND {
            // a battle-plan order: its plan read now against what the tool noted before the post, never the tool
            let early = mode == VerdictMode::Early;
            let outcome = plan_look(process, &expect)
                .map(|o| plan_judge::in_mode(o, early))
                .unwrap_or(journal::Outcome::Unknown);
            return Some(
                self.receipts
                    .judge_posted(id, outcome, mode == VerdictMode::Final)
                    .map(|r| json!({"receipt": r})),
            );
        }
        if expect["kind"] != inproc_moves::EXPECT_KIND {
            return None;
        }
        // one headings and one provinces read per round of looks at a batch's moves (crate::image::with_kept_reads)
        let headings = crate::image::batch_kept("look.headings", || {
            ui::read(process, armies::division_headings)
        });
        let at = crate::image::batch_kept("look.provinces", || {
            ui::read(process, armies::division_provinces)
        });
        // a move the game executed takes its heading only once the game's path search ends, which is not the frame
        // that ran the command (the bench: executed by the module's number, the look after it and the next picture
        // read the old heading, a later one the new): an unchanged heading is conclusive only at the last look
        let outcome = match (headings, at) {
            (Ok(h), Ok(a)) => {
                inproc_moves::judge(&expect, &h, &a, inproc_moves::settled_look(mode))
            }
            _ => journal::Outcome::Unknown,
        };
        Some(
            self.receipts
                .judge_posted(id, outcome, mode == VerdictMode::Final)
                .map(|r| json!({"receipt": r})),
        )
    }
}

impl Commands for MacClock {
    fn order_lane_takes(&self, name: &str, args: &Value) -> bool {
        args.as_object()
            .is_some_and(|a| order_lane::eligible(self, name, a))
    }
    fn tools(&self) -> Vec<Value> {
        let mut list = mac_tool_list();
        list.extend(crate::test_tools::tools());
        list
    }
    // Broker allowlist note: `hoi4_country_status` is a pure read (no lease,
    // no input, no cursor); an external broker allowlist that names the other
    // read-only tools (hoi4_armies, hoi4_states, hoi4_events) should list it too.
    fn supports(&self, name: &str) -> bool {
        inproc_capture::install();
        fleetops::handles(name)
            || name == camera::TOOL
            || crate::test_tools::handles(name)
            || leader_act::TOOLS.contains(&name)
            || learn_tools::READS.contains(&name)
            || name == learn_tools::ACT
            || name == learn_tools::RUN
            || faction::handles(name)
            || name == invasion::TOOL
            || name == weather::TOOL
            || name == army_hq::TOOL
            || name == invasion_gates::TOOL
            || name == pockets::TOOL
            || name == officer_state::TOOL
            || name == inproc_decisions::TOOL
            || name == defines_read::TOOL
            || name == abilities::TOOL
            || name == raids::TOOL
            || name == raids::ACT
            || name == typed::TOOL
            || name == typed::ACT
            || name == landspec::TOOL
            || name == landspec::ACT
            || name == navair::TOOL
            || name == navair::ACT
            || matches!(
                name,
                "hoi4_daily_governor"
                    | "hoi4_navy_ui"
                    | "hoi4_fleet_mission"
                    | "hoi4_fleet_region"
                    | "hoi4_fleet_create"
                    | "hoi4_naval_production_options"
                    | "hoi4_fleet_admiral"
                    | "hoi4_fleets"
                    | "hoi4_convoys"
                    | "hoi4_stockpile"
                    | "hoi4_air"
                    | "hoi4_designs"
                    | "hoi4_input_lease"
                    | "hoi4_time"
                    | "hoi4_research_start"
                    | "hoi4_focus_start"
                    | "hoi4_production_add"
                    | "hoi4_production_set"
                    | "hoi4_production_priority"
                    | "hoi4_construction_add"
                    | "hoi4_construction_open"
                    | "hoi4_construction_select"
                    | "hoi4_construction_find_state"
                    | "hoi4_construction_place"
                    | "hoi4_construction_clear_selection"
                    | "hoi4_construction_find_open"
                    | "hoi4_politics_options"
                    | "hoi4_politics_choose"
                    | "hoi4_decisions_list"
                    | "hoi4_decision_take"
                    | "hoi4_division_templates"
                    | "hoi4_train"
                    | "hoi4_deploy_locations"
                    | "hoi4_armies"
                    | "hoi4_army_state"
                    | "hoi4_country_status"
                    | "hoi4_resources"
                    | "hoi4_production_shortages"
                    | "hoi4_industry"
                    | "hoi4_economy_detail"
                    | "hoi4_diplomacy_state"
                    | "hoi4_diplomacy_countries"
                    | "hoi4_peace_status"
                    | "hoi4_peace_options"
                    | "hoi4_peace_take"
                    | "hoi4_peace_submit"
                    | "hoi4_peace_exit"
                    | "hoi4_trade"
                    | "hoi4_trade_set"
                    | "hoi4_auto_import"
                    | "hoi4_doctrines"
                    | "hoi4_mios"
                    | "hoi4_intelligence"
                    | "hoi4_research_extras"
                    | "hoi4_states"
                    | "hoi4_wars"
                    | "hoi4_reach"
                    | "hoi4_war_stats"
                    | "hoi4_battles"
                    | "hoi4_alerts"
                    | "hoi4_occupation"
                    | "hoi4_war_risk"
                    | "hoi4_save"
                    | "hoi4_railway_build"
                    | "hoi4_construction_order"
                    | "hoi4_front_plan"
                    | "hoi4_province_graph"
                    | "hoi4_province_controllers"
                    | "hoi4_intel_ledger"
                    | "hoi4_encirclement_candidates"
                    | "hoi4_war_goal_targets"
                    | "hoi4_events"
                    | "hoi4_event_choose"
                    | "hoi4_diplomacy"
                    | "hoi4_diplomacy_act"
                    | "hoi4_army_create"
                    | "hoi4_army_assign_plan"
                    | "hoi4_army_assign"
                    | "hoi4_army_front"
                    | "hoi4_army_attack"
                    | "hoi4_army_plan"
                    | "hoi4_army_offensive"
                    | "hoi4_army_fallback"
                    | "hoi4_army_area_defense"
                    | "hoi4_paradrop"
                    | "hoi4_army_exercise"
                    | "hoi4_army_move"
                    | "hoi4_army_commander"
                    | "hoi4_commanders"
                    | "hoi4_supply"
                    | "hoi4_template_get"
                    | "hoi4_legibility"
                    | "hoi4_template_create"
                    | "hoi4_template_edit"
                    | "hoi4_template_rename"
                    | "hoi4_template_delete"
                    | "hoi4_template_options"
                    | "hoi4_design_options"
                    | "hoi4_design_create"
                    | "hoi4_design_obsolete"
                    | "hoi4_design_set_production"
                    | "hoi4_special_projects"
                    | "hoi4_special_projects_panel"
                    | "hoi4_special_project_assign"
                    | "hoi4_special_project_stop"
                    | "hoi4_special_project_unassign"
                    | "hoi4_special_project_recruit"
                    | "hoi4_doctrine_adopt"
                    | "hoi4_officer_corps"
                    | "hoi4_mio_design_team"
                    | "hoi4_mio_policy"
                    | "hoi4_mio_trait"
                    | "hoi4_mio_line"
                    | "hoi4_agency_create"
                    | "hoi4_agency_upgrade"
                    | "hoi4_operative_recruit"
                    | "hoi4_operative_assign"
                    | "hoi4_operation_start"
                    | "hoi4_army_group_create"
                    | "hoi4_army_split"
                    | "hoi4_army_merge"
                    | "hoi4_army_gather"
                    | "hoi4_army_motorization"
                    | "hoi4_army_rename"
                    | "hoi4_army_detach"
                    | "hoi4_map_mode"
                    | "hoi4_map_daynight"
                    | "hoi4_occupation_law"
                    | "hoi4_division_disband"
                    | "hoi4_state_slots"
                    | "hoi4_air_wings"
                    | "hoi4_air_mission"
                    | "hoi4_air_rebase"
                    | "hoi4_air_wing_create"
                    | "hoi4_air_wing_disband"
                    | "hoi4_air_hold"
                    | "hoi4_air_attach"
                    | "hoi4_air_wing_split"
                    | "hoi4_air_wing_merge"
                    | "hoi4_air_region_probe"
                    | "hoi4_air_regions"
            )
    }
    fn wait_events(&self) -> Option<Arc<crate::protocol::worker_events::Events>> {
        Some(self.daily.events())
    }
    fn plan_path(&self) -> Option<std::path::PathBuf> {
        Some(self.directory.join("plan.json"))
    }
    fn test_content(
        &self,
        process: &dyn Process,
    ) -> Option<(std::path::PathBuf, Vec<(String, std::path::PathBuf)>)> {
        let exe = process.identity()?.exe.clone();
        let install = mapdata::install_dir(&exe).ok()?;
        Some((install, modlayer::enabled_mods(&exe)))
    }
    fn fair_facts(
        &self,
        process: &dyn Process,
    ) -> Option<std::sync::Arc<crate::fair_guard::Facts>> {
        let exe = process.identity()?.exe.clone();
        mapdata::game_dir(&exe)
            .ok()
            .map(|dir| fair_facts::facts(&dir))
    }
    fn date_stop_status(&self) -> Option<Value> {
        Some(self.daily.date_stop_status())
    }
    fn skill_run(
        &self,
        process: &dyn Process,
        args: &Value,
        call: &dyn Fn(&str, &Value) -> Result<Value>,
    ) -> Option<Result<Value>> {
        let listed = self.tools();
        Some(learn_tools::skill_run(
            &self.directory,
            process,
            &listed,
            call,
            args,
        ))
    }
    fn capabilities(&self) -> Value {
        json!({"transport":"ordinary macOS CGEvent keys to the front-most owned window","actions":["set_paused","set_speed","research_start","focus_start","production_add","production_set","construction_add","politics_options","politics_choose","decisions_list","decision_take","train","deploy_locations","army_create","army_assign","army_front","army_plan","army_offensive","event_choose","diplomacy","diplomacy_act","army_commander","army_group_create","army_split","template_create","template_edit","template_rename","template_delete","template_options","design_options","design_create","design_obsolete","design_set_production","state_slots","air_wings","air_mission","plan_run"],"lease":"exclusive configured controller","input_profile":{"name":"macos_cocoa_absolute_1920x1080_v1","checked_at_bind":true,"rechecked_before_each_input":true,"diagnostic_alone_authorizes_input":false},"construction_panel":{"enabled":self.construction_panel,"qualification_only":true,"ordinary_key":"t","live_delivery_verified":false,"input_retry":false},"construction_selection":{"enabled":self.construction_selection,"qualification_only":true,"ordinary_clicks_max":1,"input_retry":false,"placement":false},"construction_placement":{"enabled":self.construction_placement,"qualification_only":true,"ordinary_clicks_max":1,"full_picker_verified":false,"atomic_event_verified":false},"construction_cancellation":{"enabled":self.construction_cancellation,"qualification_only":true,"ordinary_key":"escape","ordinary_key_presses_max":1,"input_retry":false,"worker":false},"construction_find_open":{"enabled":self.construction_find_open,"qualification_only":true,"transport":"ordinary_left_click","ordinary_clicks_max":1,"cursor_moves_max":1,"ordinary_key_presses":0,"input_retry":false,"worker":false},"construction_navigation":{"enabled":self.construction_navigation,"qualification_only":true,"already_open_only":true,"input_retry":false,"placement":false},"daily_governor":self.daily.capabilities(),"native_posting":false,"full_campaign_acceptance":false,"inproc_session":inproc_session::stats(),"clock_lane":clock_lane::stats(),"order_lane":order_lane::stats()})
    }
    fn call(&self, process: &dyn Process, name: &str, arguments: &Value) -> Result<Value> {
        // the run's plan decides whether the TESTING-only module family switch (HOI4_INPROC_OFF) holds
        inproc::note_run_dir(&self.directory);
        // A learned skill runs through the server (Commands::skill_run, review 1210 finding 6): its steps pass
        // the visibility rule and the FAIR guard there. Reaching the adapter directly is refused.
        if name == learn_tools::RUN {
            return Err(Error::new(
                "capability_unavailable",
                "hoi4_skill_run runs through the server's entry (its steps are guarded there)",
            ));
        }
        // A look at an earlier order (its request id already in the journal) while an input tool holds `Control`:
        // one [look] row with its ms when it ends, so the journal lock's effect on looks is measured
        let _look = arguments
            .get("request_id")
            .and_then(Value::as_str)
            .filter(|id| self.receipts.receipt_exists(id))
            .filter(|_| {
                matches!(
                    self.state.try_lock(),
                    Err(std::sync::TryLockError::WouldBlock)
                )
            })
            .map(|id| LookRow {
                tool: name.to_string(),
                id: id.to_string(),
                start: Instant::now(),
            });
        // Plan role names (army_layout name_hint) stand for the army bound to the role; a
        // settlement of an earlier dispatch resolves the same way, so its action still matches.
        let (resolved_arguments, resolved) = crate::call_ms::part("roles", || {
            self.resolve_army_roles(process, name, arguments)
        });
        let arguments = resolved_arguments.as_ref().unwrap_or(arguments);
        // An order (a call with a request_id) writes where its seconds went (crate::phase).
        let order = arguments
            .get("request_id")
            .is_some()
            .then(crate::phase::begin);
        // bridge c9: the call's request id travels with each of its in-process posts (inproc_session.rs), and the
        // answer names the stage the request reached (the module's receipt plus this tool's own read-back)
        // c10 (CONTRACT v2 item 4): a later look at a posted order whose tool noted what it sent is
        // judged here from fresh reads, without entering the tool (no baseline of its own needed)
        if let Some(answer) = self.judge_noted(process, arguments) {
            return answer;
        }
        let replay = arguments
            .get("request_id")
            .and_then(Value::as_str)
            .and_then(|id| self.receipts.settled_status(id));
        let build = crate::builds::READER_BUILD;
        let (((mut result, unverified), failed), posts) = inproc_session::with_request_posts(
            arguments.get("request_id").and_then(Value::as_str),
            || {
                crate::xlayout::with_read_record(build, || {
                    crate::xlayout::with_field_notes(|| {
                        self.call_resolved(process, name, arguments)
                    })
                })
            },
        );
        // JV1b: a read (no request id) whose answer holds an empty list and that went through fields not
        // validated on this game build answers unsupported_field, never [] (crate::xlayout::refuse_empty_lists).
        // JV1c: nor when one of its reads failed and the tool swallowed the failure (read_failed, with the hops).
        // JV1e: beside a list that read real data, an empty list through unvalidated fields is kept and flagged
        // (`unverified_fields`), not refused (crate::xlayout::flag_or_refuse_empty_lists).
        if arguments.get("request_id").is_none() {
            if let Some(e) = result.as_mut().ok().and_then(|v| {
                crate::xlayout::refuse_failed_lists(v, &failed, build)
                    .or_else(|| crate::xlayout::flag_or_refuse_empty_lists(v, &unverified, build))
            }) {
                result = Err(e);
            }
        }
        if !failed.is_empty() {
            if let Err(e) = result.as_mut() {
                if e.data.is_none() {
                    e.data = Some(json!({"read_failures": failed}));
                }
            }
            eprintln!(
                "[read_failed] {}",
                json!({"tool": name, "ok": result.is_ok(), "read_failures": failed})
            );
        }
        if let Ok(v) = result.as_mut() {
            inproc_session::attach_posts(v, posts);
            inproc_session::annotate(v);
            if let Some(status) = replay {
                inproc_session::mark_replay(v, &format!("{status:?}"));
            }
        }
        if let Some(parts) = order.and_then(crate::phase::Order::finish) {
            eprintln!(
                "[order] {}",
                json!({"tool": name, "kind": order_kind(name, arguments),
                    "ok": result.is_ok(),
                    "status": result.as_ref().ok().and_then(|v| v.get("status")
                        .or_else(|| v.get("receipt").and_then(|r| r.get("status")))).cloned(),
                    "error": result.as_ref().err().map(|e| e.code),
                    "ms": parts})
            );
            if let Some(row) = input_orders_row(name, &json!(parts)) {
                eprintln!("[input_orders] {row}");
            }
        }
        if resolved.is_empty() {
            return result;
        }
        let note: serde_json::Map<String, Value> = resolved
            .iter()
            .map(|(asked, army)| (asked.clone(), json!(army)))
            .collect();
        match result {
            Ok(mut value) => {
                if let Some(object) = value.as_object_mut() {
                    object.insert("army_resolved".into(), Value::Object(note));
                }
                Ok(value)
            }
            Err(mut e) => {
                let named: Vec<String> = resolved
                    .iter()
                    .map(|(asked, army)| format!("{asked} is {army}"))
                    .collect();
                e.message = format!("{} (plan role: {})", e.message, named.join(", "));
                Err(e)
            }
        }
    }
}
/// J3c: adopt the in-process channel the run's launcher opened (RUN/inproc.json) when the environment names none.
pub fn adopt_run_channel(directory: &std::path::Path) {
    inproc::adopt_run_channel(directory)
}
/// One look answered while `Control` was held (see `MacClock::call`): written when the look ends.
struct LookRow {
    tool: String,
    id: String,
    start: Instant,
}
impl Drop for LookRow {
    fn drop(&mut self) {
        eprintln!(
            "[look] {}",
            json!({"unix_ms": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
                   "tool": self.tool, "request_id": self.id, "control_held": true,
                   "ms": (self.start.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0})
        );
    }
}
/// The clock journal's lock (see `Control::journal`).
fn lock_journal(j: &Mutex<Journal>) -> Result<std::sync::MutexGuard<'_, Journal>> {
    j.lock()
        .map_err(|_| Error::new("action_uncertain", "Clock journal lock is poisoned"))
}
impl MacClock {
    /// `Control` for one call (input_busy while another call holds it); its lease and identity are copied for the
    /// clock lane when it is let go.
    fn hold(&self) -> Result<Held<'_>> {
        let control =
            crate::daily_worker::input_state(&self.gate, &self.state, || self.daily.input_check())?;
        Ok(Held {
            control,
            mirror: &self.lane.mirror,
        })
    }
    fn call_resolved(&self, process: &dyn Process, name: &str, arguments: &Value) -> Result<Value> {
        // the name this call waits and holds the controller by (crate::controller_queue)
        let _calling = crate::controller_queue::calling(name);
        // this call's own controller wait is what its [action] row reports
        let _ = crate::controller_queue::take_waited();
        // D12: the argument rules the replay gate applies offline (crate::arg_check), applied here first, so the
        // server's answer and the gate's are the same
        crate::arg_check::check(name, arguments)?;
        // live probe 13+: the bare `hoi4_time {}` was refused ("Supply a clock target"); a read of date, pause
        // and speed needs no target, no request id and no input backend
        if name == "hoi4_time" && time_is_read(arguments) {
            let v = crate::game::snapshot(process)?;
            return Ok(
                json!({"read":true,"date":v["date"],"paused":v["paused"],"speed":v["speed"]}),
            );
        }
        // A request_id already in the journal is a settlement of an earlier dispatch: let it
        // through so a typo's open journal can still be settled.
        let journaled = arguments
            .get("request_id")
            .and_then(Value::as_str)
            .is_some_and(|id| self.receipts.receipt_exists(id));
        // Real campaigns never pause: an action (not the clock tool, not the peace screens) that
        // changes the pause state through its own input gets the starting state put back (see
        // pause_guard; Ethiopia run 11: the game stood paused for 100 s after a plan-runner
        // tick with a focus and a front).
        // A read that drives the interface (hoi4_politics_options opens the seat's window) can
        // pause the game as surely as an action: every call is guarded, a memory read only costs
        // two clock reads (pm2: the game stood paused for four minutes after a
        // politics read sent without a request id).
        // A run that fixes the game speed (HOI4_SPEED_LOCK=<internal speed 0..4>, set by a
        // no-pause campaign) refuses a player's speed change to another value: pr1
        // the player set speed 2 for a stretch of 1937 against a brief that says speed 3.
        if name == "hoi4_time" && !crate::autopilot::autopilot().in_step() {
            // the run's player is an agent: its speed change is not a human's (plan_speed)
            crate::plan_run::note_agent_speed();
            if let Some(Err(e)) = arguments
                .get("speed")
                .and_then(Value::as_i64)
                .map(|want| speed_lock(std::env::var("HOI4_SPEED_LOCK").ok().as_deref(), want))
            {
                return Err(e);
            }
        }
        let guard_pause = !journaled
            && name != "hoi4_time"
            && !name.starts_with("hoi4_peace")
            && process.identity() == self.process.identity();
        // A key the system took instead of the game (macOS menu tracking) stops the game clock:
        // the stall after our last key is looked at before an action starts and after it ends.
        let health_before = (guard_pause && arguments.get("lease_token").is_some())
            .then(|| menu_guard::check(process, &*self.keys, &self.pause))
            .flatten();
        let scope = guard_pause.then(|| crate::call_ms::part("pause_begin", || self.pause.begin()));
        let menus_before = ui::menus_closed();
        let sent_before = crate::pause_guard::sent_on_this_thread();
        let started = std::time::Instant::now();
        // A direct player order on an army takes it from the executor's war rules for a while.
        if name.starts_with("hoi4_army_") && !crate::autopilot::autopilot().in_step() {
            if let Some(army) = arguments.get("army").and_then(Value::as_str) {
                if arguments.get("request_id").is_some() {
                    crate::autopilot::autopilot().claim(army);
                }
            }
        }
        // Army orders leave the camera at unit level so a spectator can follow the units
        // (maintainer); the strategic view comes back before the next action that
        // is not an army order.
        let army_tool = name.starts_with("hoi4_army_");
        // the spectator camera owns the view between actions; a tool that never
        // uses the map (a panel, an in-process order) leaves it where the camera put it
        // ONE OWNER: the camera owns the view only while the executor steps it (camera::owns_view)
        let camera_on = camera::owns_view();
        let camera_tool = name == camera::TOOL;
        // c10 batch (hoi4_orders): no zoom, no Escape, no panel sweep, no screen preparation: the
        // order goes in process or is refused ui_route_only (crate::image::no_ui)
        let no_ui = crate::image::no_ui();
        // an order the module lane will try takes no screen preparation either: it sends no input, and keys pressed
        // here while an input order holds the controller land in that order's UI run
        let no_ui = no_ui
            || order_lane::eligible(
                self,
                name,
                arguments.as_object().unwrap_or(&serde_json::Map::new()),
            );
        // the clock needs no map: its write goes by the module or two keys, never a zoom
        // SCREEN PREPARATION ONLY FOR INPUT: the zoom, the deselection and the army screen below are held until the
        // action's first input or camera read (crate::pause_guard::prepare_before_input); an order the module serves
        // by command sends neither and pays none of it (1.4 s of zoom on every non-army order, 0.5 s of army screen
        // on the first army order after one, measured on the execution bench)
        let zoom_first = !army_tool
            && !no_ui
            && !camera_tool
            && name != "hoi4_time"
            && !(camera_on && camera::panel_only(name))
            && !journaled
            && arguments.get("request_id").is_some()
            && process.identity() == self.process.identity();
        // An action that is not an army order starts with nothing selected: a selection left
        // by the last army order keeps the unit list and the battle-plan bar over the map and
        // the panels, and map clicks then land on them or become orders.
        let deselect_first = !army_tool
            && !no_ui
            && !camera_tool
            && !journaled
            && name != "hoi4_time"
            && arguments.get("lease_token").is_some()
            && process.identity() == self.process.identity();
        // NO PANEL OF OURS IS LEFT OVER THE MAP (builder 284D, pr9b and the cut9 stream clip: a
        // research window and event boxes stood over the map during the Polish war): an input
        // action that found no top-bar panel open closes any its own steps left open, with a log
        // line naming it; a panel open before it (a human's) is left alone
        let sweep = !journaled
            && !no_ui
            && !camera_tool
            && sweeps_panels(name)
            && arguments.get("lease_token").is_some()
            && process.identity() == self.process.identity();
        let mut panels_before = sweep
            .then(|| ui::read(self.process.as_ref(), panelkit::open_panels).ok())
            .flatten();
        // the watchdog: panels an earlier sweep of ours could not close are closed first
        if panels_before
            .as_ref()
            .is_some_and(|open| !open.is_empty() && left_by_us(open))
        {
            close_left_panels(
                self.process.as_ref(),
                &*self.keys,
                &format!("watchdog before {name}"),
            );
            panels_before = ui::read(self.process.as_ref(), panelkit::open_panels).ok();
        }
        let army_first = !journaled
            && self.army_screen_needed(process, name, arguments.get("lease_token").is_some());
        let prep = ScreenPrep {
            zoom: zoom_first,
            deselect: deselect_first,
            army: army_first,
        };
        crate::pause_guard::prepare_before_input(
            prep.any()
                .then(|| prep.held(name, self.process.clone(), self.keys.clone())),
        );
        let result = (if journaled {
            Ok(())
        } else {
            crate::call_ms::part("names", || {
                army_names_exist(process, name, arguments, &|| self.army_roles_text())
            })
        })
        .and_then(|()| crate::call_ms::part("tool", || self.call_inner(process, name, arguments)))
        .and_then(not_applied_is_error);
        // an action that sent no input and read no camera needed no screen: its preparation is dropped unrun
        crate::pause_guard::prepare_before_input(None);
        let _ = screenmap::take_unprepared();
        if army_tool && result.is_err() {
            // a failed army order may have left a window or a selection behind
            army_screen_forget();
        }
        if panels_before.as_ref().is_some_and(Vec::is_empty)
            && crate::pause_guard::sent_on_this_thread() != sent_before
        {
            close_left_panels(self.process.as_ref(), &*self.keys, name);
        }
        // Map actions zoom in to aim (Find, border clicks); give the player and the viewer the
        // strategic view back afterwards. Best effort: never changes the tool's result.
        // with the spectator camera on, the camera's next step returns the view to
        // its subject instead (the next map action still starts from the strategic height above)
        // only after an action that sent input: one by command never moved the camera
        if MAP_TOOLS.contains(&name)
            && !army_tool
            && !camera_on
            && crate::pause_guard::sent_on_this_thread() != sent_before
            && process.identity() == self.process.identity()
        {
            let _ = screenmap::restore_zoom(self.process.as_ref(), &*self.keys);
        }
        if !camera_tool && !journaled && arguments.get("request_id").is_some() {
            camera::note_action(process, name, arguments);
            // the cursor leaves the map at once: a cursor left where the order clicked raised
            // province, fleet and naval tooltips in 3 of 12 c287a war samples
            // only after a call that moved the cursor or pressed a key itself: a call by command (a module clock
            // write) or one refused input_busy has none, and a park then is a cursor move during another tool's UI
            // run that also cost each clock write 120 ms (measured live: every try 125 ms, 9 refused tries 3.17 s)
            if camera_on
                && crate::pause_guard::sent_on_this_thread() != sent_before
                && process.identity() == self.process.identity()
            {
                let _ = camera::park(&*self.keys);
            }
        }
        let Some(scope) = scope else {
            return result;
        };
        let sent = crate::pause_guard::sent_on_this_thread() != sent_before;
        let mut verdict = crate::call_ms::part("pause_end", || {
            if !sent {
                scope.untouched()
            } else {
                end_pause_scope(self.process.as_ref(), &*self.keys, scope, menus_before)
            }
        });
        // A pause of ours on a game found running that the pause key did not undo: the fallback route (the
        // module's clock write, proven by the hour moving); still paused, the call answers left_paused, never a
        // quiet success (bed logs: hoi4_army_group_create and hoi4_research_start answered ok with restored false).
        let mut left_paused = None;
        if let Some(why) = pause_left_by_us(&verdict) {
            match restore_running(&mut LiveResume {
                process: self.process.as_ref(),
                keys: &*self.keys,
            }) {
                Resume::Running { .. } => {
                    verdict.restored = Some(true);
                    verdict.after = Some(false);
                }
                Resume::LeftPaused { why: more } => left_paused = Some(format!("{why}; {more}")),
            }
        }
        let health = health_before.or_else(|| {
            sent.then(|| menu_guard::check(process, &*self.keys, &self.pause))
                .flatten()
        });
        let waited = crate::controller_queue::take_waited();
        let controller = if order_lane::take_answered() {
            "lane"
        } else if waited.is_some() {
            "held"
        } else {
            "none"
        };
        // the day row counts each tool's calls per game day (popup.rs: a repeated read shows)
        popup::note_call(name, result.is_ok());
        // One context line per action for the run report: which actions changed the pause
        // state, whether the change was our own input and whether it was put back.
        eprintln!(
            "[action] {}",
            json!({"unix_ms": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            "tool": name,
            "request_id": arguments.get("request_id"),
            "ms": started.elapsed().as_millis() as u64,
            "ok": result.is_ok(),
            "error": result.as_ref().err().map(|e| e.code),
            // the error's own text (an inproc_channel or a refusal says why), cut to keep the row short
            "error_message": result.as_ref().err().map(|e| e.message.chars().take(300).collect::<String>()),
            "paused_before": verdict.before,
            "paused_after": verdict.after,
            "self_pause": verdict.ours,
            "restored": verdict.restored,
            "input_health": health,
            "executor": crate::autopilot::autopilot().in_step(),
            // "lane": answered by the module lane beside the controller (order_lane.rs); "held": it took the
            // controller through the queue, waiting wait_ms; "none": it never asked for it
            "controller": controller,
            "wait_ms": waited.map(|d| d.as_millis() as u64),
            // a read names no request and holds no lease: never counted as an order
            "kind": if arguments.get("request_id").is_none() && arguments.get("lease_token").is_none() {
                "read"
            } else {
                "order"
            }})
        );
        crate::exec_loop::note_action_pause(
            name,
            arguments.get("request_id").is_some(),
            verdict.before,
            verdict.after,
        );
        let result = match health {
            Some(report) => result.map(|mut value| {
                if let Some(object) = value.as_object_mut() {
                    object.insert("input_health".into(), report);
                }
                value
            }),
            None => result,
        };
        if let Some(why) = left_paused {
            return Err(left_paused_error(name, result, &why));
        }
        if !verdict.ours {
            return result;
        }
        // The caller sees it too: a pause of ours is a defect to count even when undone.
        result.map(|mut value| {
            if let Some(object) = value.as_object_mut() {
                object.insert(
                    "pause_guard".into(),
                    json!({"changed_by_own_input": true,
                        "paused_before": verdict.before,
                        "restored": verdict.restored}),
                );
            }
            value
        })
    }
    /// Role bindings the executor keeps (plan_state.json `layout` next to plan.json) and the
    /// role names of the plan (`army_layout`); empty without a plan.
    fn army_roles(&self) -> (std::collections::BTreeMap<String, String>, Vec<String>) {
        let plan = self.directory.join("plan.json");
        let saved = std::fs::read(crate::plan_run::state_path(&plan))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .unwrap_or(Value::Null);
        let planned = crate::plan_run::read_plan(&plan)
            .map(|p| army_roles::planned(&p))
            .unwrap_or_default();
        (army_roles::bound(&saved), planned)
    }
    fn army_roles_text(&self) -> String {
        let (bound, planned) = self.army_roles();
        army_roles::describe(&bound, &planned)
    }
    /// The arguments with plan role names rewritten to their armies (None when nothing was),
    /// and each (asked, army). Reads the armies only when an army argument is given.
    #[allow(clippy::type_complexity)]
    fn resolve_army_roles(
        &self,
        process: &dyn Process,
        name: &str,
        arguments: &Value,
    ) -> (Option<Value>, Vec<(String, String)>) {
        if !army_roles::addressed(name) || process.identity() != self.process.identity() {
            return (None, Vec::new());
        }
        let asked = army_roles::asked(arguments);
        if asked.is_empty() {
            return (None, Vec::new());
        }
        // inside a batch the orders share one read of the names (nothing of the batch reached the game yet)
        let Ok(names) = crate::image::batch_kept("roles.army_names", || {
            armies::armies(process).map(|view| army_and_group_names(&view))
        }) else {
            return (None, Vec::new());
        };
        if asked.iter().all(|a| names.contains(a)) {
            return (None, Vec::new());
        }
        let (bound, _) = self.army_roles();
        let (out, done) = army_roles::rewrite(arguments, &names, &bound);
        if done.is_empty() {
            (None, done)
        } else {
            (Some(out), done)
        }
    }
    /// Army orders need the political map with no panel over it: a run left the map in naval
    /// mode with the diplomacy panel open and every army order failed until both were cleared
    /// by hand (Ethiopia run 10). F1 is the game's own political map-mode key.
    /// The game's paused flag, read like the clock tool reads it (None when unreadable).
    /// Whether an army order needs the army screen prepared (when it sends input: `ScreenPrep`).
    fn army_screen_needed(&self, process: &dyn Process, name: &str, leased: bool) -> bool {
        // Input (panel closing, F1) only for actions: a lease-free read such as
        // hoi4_army_assign_plan runs on the read lane, beside an action, and must send nothing.
        let army_tool =
            (name.starts_with("hoi4_army_") || name == "hoi4_division_disband") && leased;
        // the army order just before this one prepared the screen and no other action ran
        // since (w129a + p129a: 149 of 268 army orders followed another army order
        // and each paid the panel check, F1 and its settle again, about 0.35 s)
        army_tool
            && process.identity() == self.process.identity()
            && !crate::image::no_ui()
            && !army_screen_fresh()
    }
}

/// The screen an input action needs, held until its first input or camera read (`crate::pause_guard`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScreenPrep {
    /// the strategic zoom back (an army order left the camera at unit level)
    zoom: bool,
    /// nothing selected (a selection left by an army order keeps the unit list over the map)
    deselect: bool,
    /// the army screen: panels closed, the political map mode
    army: bool,
}
impl ScreenPrep {
    fn any(self) -> bool {
        self.zoom || self.deselect || self.army
    }
    fn held(
        self,
        tool: &str,
        process: Arc<dyn Process + Send + Sync>,
        keys: Arc<dyn GameInput>,
    ) -> Box<dyn FnOnce() -> Result<()>> {
        let tool = tool.to_string();
        Box::new(move || {
            let started = std::time::Instant::now();
            let (process, keys) = (process.as_ref(), keys.as_ref());
            if self.zoom {
                let _ = screenmap::restore_zoom(process, keys);
            }
            if self.deselect {
                // any other action may open a panel or change the map mode: the next army order
                // prepares the screen again
                army_screen_forget();
                let _ = armies::clear_selection(process, keys);
            }
            let army = if self.army {
                panelkit::close_panels(process, keys)
                    .and_then(|_| mapmode::press_slot(process, keys, 122))
                    .map(|_| {
                        crate::phase::sleep(std::time::Duration::from_millis(150));
                        army_screen_prepared();
                    })
            } else {
                Ok(())
            };
            eprintln!(
                "[screen_prep] {}",
                json!({"tool": tool, "zoom": self.zoom, "deselect": self.deselect, "army": self.army,
                    "ok": army.is_ok(), "ms": started.elapsed().as_millis()})
            );
            army
        })
    }
}

/// Whether an action's panels are swept after it: not the clock's, and not the generic route's
/// (hoi4_ui_act and the skills made of it open windows on purpose; the agent closes them by the
/// same route, and a sweep after them shut what the act had just opened: G1b).
fn sweeps_panels(name: &str) -> bool {
    !matches!(name, "hoi4_time" | "hoi4_ui_act" | "hoi4_skill_run")
}

/// Panels a sweep of ours left open (its close did not take): the next action closes them first.
static LEFT_PANELS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
fn left_by_us(open: &[String]) -> bool {
    LEFT_PANELS
        .lock()
        .is_ok_and(|l| !l.is_empty() && open.iter().all(|p| l.contains(p)))
}

/// Close the top-bar panels an action left open (it found none open), logging what it closed:
/// `[closed] {"after": tool, "panels": [...], "ok": bool}` on stderr.
fn close_left_panels(process: &dyn Process, keys: &dyn GameInput, after: &str) {
    let Ok(left) = ui::read(process, panelkit::open_panels) else {
        return;
    };
    if left.is_empty() {
        return;
    }
    let closed = panelkit::close_panels(process, keys);
    let still = ui::read(process, panelkit::open_panels).unwrap_or_default();
    if let Ok(mut l) = LEFT_PANELS.lock() {
        l.clone_from(&still);
    }
    eprintln!(
        "[closed] {}",
        json!({"after": after, "panels": left, "ok": closed.is_ok() && still.is_empty(),
            "still_open": still})
    );
}

/// When the last army order prepared the screen (panels closed, political map): an army order
/// right after it, with no other action between, needs no second F1. A human's own clicks are
/// not seen, so the memo holds only for `ARMY_SCREEN_FRESH`.
static ARMY_SCREEN_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
const ARMY_SCREEN_FRESH: std::time::Duration = std::time::Duration::from_secs(5);
fn army_screen_fresh() -> bool {
    ARMY_SCREEN_AT
        .lock()
        .ok()
        .and_then(|g| *g)
        .is_some_and(|t| t.elapsed() < ARMY_SCREEN_FRESH)
}
fn army_screen_prepared() {
    if let Ok(mut g) = ARMY_SCREEN_AT.lock() {
        *g = Some(std::time::Instant::now());
    }
}
fn army_screen_forget() {
    if let Ok(mut g) = ARMY_SCREEN_AT.lock() {
        *g = None;
    }
}
/// Close one action's pause bracket for any input lane. The game menu is closed first (an
/// Escape with nothing left to close opens it; it pauses the game and closing it leaves the
/// game paused), then a pause state our own input changed is put back with the game's own
/// pause key. A pause by the player or a multiplayer host stays.
pub(super) fn end_pause_scope(
    process: &dyn Process,
    keys: &dyn GameInput,
    scope: crate::pause_guard::Scope<'_>,
    menus_before: u64,
) -> crate::pause_guard::Verdict {
    // A key sent as the action's last input has had its effect before the menu is looked for.
    scope.settle();
    let menu = ui::menu_shown(process);
    let _ = ui::close_menu(process, keys);
    scope.end(menu || ui::menus_closed() != menus_before, &mut |attempt| {
        // An open focus tree's search box would take the pause key as text.
        let _ = panelkit::close_focus_tree(process, keys);
        if attempt > 0 {
            // The first key changed nothing: a text box of an open panel may hold the keyboard.
            let _ = panelkit::close_panels(process, keys);
        }
        keys.press_clock(Key::Pause)
    })
}
/// The clock as a tool reads it around its own UI run: (paused, game hour), a torn read retried (a busy game day
/// tears reads; a single torn read used to count as "not running" and the save then left a running game paused for
/// 50 minutes). None: no clean read in five tries.
fn clock_now(process: &dyn Process) -> Option<(bool, i32)> {
    for _ in 0..5 {
        match crate::game::clock_context(process) {
            Ok(c) => return Some((c.paused, c.date_raw)),
            Err(e) if e.code == "torn_read" => {
                crate::phase::sleep(std::time::Duration::from_millis(3))
            }
            Err(_) => return None,
        }
    }
    None
}

/// What restoring a running game needs: the clock read, the clock key, and the module's clock write (the fallback
/// route; None when the module does not serve the clock).
trait ResumeIo {
    fn clock(&mut self) -> Option<(bool, i32)>;
    fn key(&mut self) -> Result<()>;
    fn module(&mut self) -> Option<Result<()>>;
    fn wait(&mut self, ms: u64);
}

/// How a game the tool found running was left.
#[derive(Debug, PartialEq, Eq)]
enum Resume {
    /// it runs: the clock read unpaused and the game hour moved; `route` is what unpaused it ("none": the tool's
    /// run never paused it)
    Running { route: &'static str },
    /// still paused (or not proven running) after the key and the fallback; `why` says what was seen
    LeftPaused { why: String },
}

/// A tool that found the game running leaves it running: wait for the pause its menu may still bring (600 ms),
/// unpause by the clock key, and if that does not take, by the module's clock write; running is proven by the
/// clock reading unpaused AND the game hour moving (an unpaused flag on a stalled clock is not running).
fn restore_running(io: &mut dyn ResumeIo) -> Resume {
    // the save's menu may pause a moment after the dialog closes
    let mut seen = None;
    for _ in 0..12 {
        seen = io.clock();
        if seen.is_some_and(|(p, _)| p) {
            break;
        }
        io.wait(50);
    }
    let moving = |io: &mut dyn ResumeIo, from: Option<i32>| -> bool {
        // up to 3 s for an unpaused read whose hour passes the hour first seen unpaused
        let mut base = from;
        for _ in 0..60 {
            match io.clock() {
                Some((false, h)) => match base {
                    Some(b) if h > b => return true,
                    None => base = Some(h),
                    _ => {}
                },
                Some((true, _)) => base = None,
                None => {}
            }
            io.wait(50);
        }
        false
    };
    if let Some((false, h)) = seen {
        if moving(io, Some(h)) {
            return Resume::Running { route: "none" };
        }
    }
    let mut why = Vec::new();
    match io.key() {
        Ok(()) if moving(io, None) => return Resume::Running { route: "key" },
        Ok(()) => why.push("the clock key did not set the clock moving within 3 s".to_string()),
        Err(e) => why.push(format!("the clock key failed: {}", e.code)),
    }
    // the key may have toggled it to paused again or been swallowed: the module writes the target, not a toggle
    match io.module() {
        Some(Ok(())) if moving(io, None) => return Resume::Running { route: "module" },
        Some(Ok(())) => {
            why.push("the module's unpause did not set the clock moving within 3 s".to_string())
        }
        Some(Err(e)) => why.push(format!("the module's unpause failed: {}", e.code)),
        None => why.push("the module does not serve the clock".to_string()),
    }
    Resume::LeftPaused {
        why: why.join("; "),
    }
}

struct LiveResume<'a> {
    process: &'a dyn Process,
    keys: &'a dyn GameInput,
}

impl ResumeIo for LiveResume<'_> {
    fn clock(&mut self) -> Option<(bool, i32)> {
        clock_now(self.process)
    }
    fn key(&mut self) -> Result<()> {
        // a menu left open swallows the clock key and holds the pause
        if ui::menu_shown(self.process) {
            ui::close_menu(self.process, self.keys)?;
        }
        if clock_now(self.process).is_some_and(|(p, _)| !p) {
            return Ok(());
        }
        self.keys.press_clock(Key::Pause)
    }
    fn module(&mut self) -> Option<Result<()>> {
        let req = module_clock_post(&Action::SetPaused(false));
        let mut ch = module_clock_channel(&[(String::new(), Action::SetPaused(false))])?;
        Some(ch.post_raw(req).and_then(|r| {
            if r["ok"].as_bool() == Some(true) {
                Ok(())
            } else {
                Err(Error::new("clock_refused", r.to_string()))
            }
        }))
    }
    fn wait(&mut self, ms: u64) {
        crate::phase::sleep(std::time::Duration::from_millis(ms));
    }
}

/// (pure) Why a call must still restore the clock: our own input paused a game found running and the pause key
/// did not put it back. None: nothing of ours is left.
fn pause_left_by_us(v: &crate::pause_guard::Verdict) -> Option<String> {
    (v.ours && v.before == Some(false) && v.after == Some(true) && v.restored != Some(true)).then(
        || "our own input paused the running game and the pause key did not undo it".to_string(),
    )
}

/// (pure) The answer of a call that left a running game paused: the error left_paused, carrying what the call itself
/// answered (its result stands; only the clock is wrong).
fn left_paused_error(tool: &str, result: Result<Value>, why: &str) -> Error {
    let (answer, error) = match &result {
        Ok(v) => (v.clone(), Value::Null),
        Err(e) => (Value::Null, json!({"code": e.code, "message": e.message})),
    };
    Error::new(
        "left_paused",
        format!("{tool} left the game paused, found running: {why}. Unpause it with hoi4_time before anything else"),
    )
    .with_data(json!({"left_paused": true, "tool": tool, "answer": answer, "error": error}))
}

/// The save's answer from how the game was left: a game found running and left paused is an error naming
/// left_paused (the file was written), never a quiet success.
fn save_answer(
    mut saved: Value,
    running_before: Option<bool>,
    resume: Option<Resume>,
) -> Result<Value> {
    match (running_before, resume) {
        (Some(true), Some(Resume::Running { route })) => {
            saved["resumed"] = json!(true);
            saved["resume_route"] = json!(route);
            Ok(saved)
        }
        (Some(true), Some(Resume::LeftPaused { why })) => Err(Error::new(
            "left_paused",
            format!(
                "the save was written ({}) but the game, found running, is left paused: {why}. Unpause it with hoi4_time before anything else",
                saved["saved"].as_str().unwrap_or("?")
            ),
        )
        .with_data(json!({"left_paused": true, "saved": saved["saved"], "directory": saved["directory"]}))),
        (None, _) => {
            // never read cleanly: say so (the caller's clock read decides)
            saved["pause_before_unknown"] = json!(true);
            Ok(saved)
        }
        _ => Ok(saved),
    }
}

/// Army names are checked before anything is journaled: a typo used to become an uncertain
/// dispatch that blocked every later action (seen live: "Army 1 1 ").
/// Plan role names are resolved before this check; `roles` describes them for the refusal.
fn army_names_exist(
    process: &dyn Process,
    name: &str,
    arguments: &Value,
    roles: &dyn Fn() -> String,
) -> Result<()> {
    if !name.starts_with("hoi4_army_")
        || matches!(name, "hoi4_army_create" | "hoi4_army_assign_plan")
    {
        return Ok(());
    }
    let wanted = army_roles::asked(arguments);
    if wanted.is_empty() {
        return Ok(());
    }
    // inside a batch one read of the names serves every order (the roles' resolution reads the same one)
    let names = crate::image::batch_kept("roles.army_names", || {
        armies::armies(process).map(|view| army_and_group_names(&view))
    })?;
    for w in wanted {
        if !names.contains(&w) {
            let roles = roles();
            let roles = if roles.is_empty() {
                String::new()
            } else {
                format!(" Plan roles: {roles}.")
            };
            return Err(Error::new(
                "army_unknown",
                format!(
                    "No own army or army group is named {w:?}; nothing was done. Names: {}.{roles}",
                    names.join(", ")
                ),
            ));
        }
    }
    Ok(())
}
/// Own army and army group names of a `hoi4_armies` view.
fn army_and_group_names(view: &Value) -> Vec<String> {
    let mut names: Vec<String> = view["armies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["army"].as_str().map(str::to_string))
        .collect();
    names.extend(
        view["army_groups"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| g["army_group"].as_str().map(str::to_string)),
    );
    names
}
/// A settled receipt whose target did not happen (NotApplied) or happened only in part
/// (Diverged) is a failure for the caller, never a success with a buried status (seen live:
/// an army_commander retry settled with no general and was read as success).
fn not_applied_is_error(value: Value) -> Result<Value> {
    let status = value["receipt"]["status"].as_str().unwrap_or("");
    let code = match status {
        "NotApplied" => "action_not_applied",
        "Diverged" => "action_diverged",
        _ => return Ok(value),
    };
    let detail = value["receipt"]["detail"].to_string();
    Err(Error::new(
        code,
        format!(
            "The action did not reach its target ({status}); game state now: {detail}. \
             Read the state again and send a corrected action with a NEW request_id \
             (this id stays settled)."
        ),
    ))
}
/// `organization` on hoi4_production_add and hoi4_design_set_production: the organisation the
/// line is made with. With Arms Against Tyranny a plain click on a design opens the organisation
/// chooser (interface/military_industrial_organization/industrial_organization_list.gui:
/// `industrial_organisation_list_window` at `position_default`, rows `industrial_organisation_list_item`
/// in `organisation_list`, each with `name`, `task_capacity` and its `background_button`), and the
/// tools Shift+click past it today. Choosing one is not built yet, so the argument is accepted by
/// the schema and refused before any input (`not_yet_built`); plan_run::UNBUILT_ARGS keeps the
/// executor from sending it until the chooser is driven and verified live.
///
/// `state` on hoi4_occupation_law: the law of one occupied state instead of the default law. The
/// Occupied Territories view lists each state (`occupied_territory_state_entry`, with its own
/// `select_law_button` and `selected_law`) and the state view has the same button
/// (countrystateview.gui `law_and_template_container`); the tool drives the default-law button
/// only today, so the argument is refused the same way (gap register occupation.per_state_law).
///
/// `replace` on hoi4_doctrine_adopt: swapping the folder's grand doctrine or a track's chosen
/// subdoctrine for another (the officer corps view's slot, picked again while filled). The tool
/// adopts into empty slots only and refuses a filled one before input (grand_doctrine_set,
/// track_occupied), so the argument is refused (gap register doctrines.replace_doctrine).
///
/// hoi4_occupation_law with `state`: the occupation law of that one state by the state view's own
/// CSetStateOverrideOccupationPolicyCommand (module family `occupation`; the law key goes as character codes and the
/// module writes it as the command's std::string, long form past 22 characters). The key must be a law of
/// common/occupation_laws (mods included) and is refused before any post otherwise; the game's own check decides the
/// rest (a state we or an ally control, its occupation record) and a refusal is refused_by_game_check. The per-state
/// override is not read back yet: the module's posted count is the verdict.
fn occupation_state_law(
    args: &serde_json::Map<String, Value>,
    process: &(dyn Process + Send + Sync),
    guard: &mut Guard,
    authority: &InputAuthority,
    actions: &mut journal::GameJournal,
    mut ch: inproc::Channel,
) -> Result<Value> {
    let law = string(args, "law")?;
    if args.get("via_state").is_some() {
        return Err(Error::new(
            "invalid_arguments",
            "state sets that state's own law; via_state belongs to the default law",
        ));
    }
    let state = args
        .get("state")
        .and_then(Value::as_i64)
        .filter(|s| (1..=4095).contains(s))
        .ok_or_else(|| Error::new("invalid_arguments", "state must be a state id 1..4095"))?;
    if law.is_empty()
        || law.len() > 63
        || !law.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(Error::new(
            "invalid_arguments",
            "law: an occupation law key (letters, digits, _; 1..63)",
        ));
    }
    let exe = process
        .identity()
        .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
        .exe
        .clone();
    let laws = occlaw::laws(&game_content(&exe)?.content);
    if !laws.is_empty() && !laws.iter().any(|l| l.key == law) {
        let keys: Vec<&str> = laws.iter().map(|l| l.key.as_str()).collect();
        return Err(Error::new(
            "invalid_arguments",
            format!(
                "{law} is no occupation law of common/occupation_laws ({}); nothing was sent",
                keys.join(", ")
            ),
        ));
    }
    let mut vals = vec![state];
    vals.extend(law.bytes().map(i64::from));
    let req = inproc_units::request("occupation.state_law", &[0], &[], &vals, None)?;
    let id = string(args, "request_id")?;
    let token = string(args, "lease_token")?;
    let epoch = guard.observe(process)?.epoch;
    authority.authorize(token, &epoch)?;
    let what = json!({"kind":"occupation_state_law","state":state,"law":law});
    let mut reply = Value::Null;
    let refused = std::cell::Cell::new(false);
    let mut settle = || -> Result<journal::Outcome> {
        Ok(if refused.get() {
            journal::Outcome::Unchanged(json!({"refused_by_game_check": true}))
        } else {
            journal::Outcome::Unobservable
        })
    };
    let mut dispatch = || {
        authority.authorize(token, &epoch)?;
        match ch.post_raw(req.clone()) {
            Ok(body) => match inproc_units::routed(body, "this law for this state now (a state we or an ally control, its occupation record)") {
                inproc::Routed::Done(body) => {
                    reply = body;
                    Ok(())
                }
                inproc::Routed::Refused(what) => {
                    refused.set(true);
                    Err(inproc::refused_error(&what))
                }
                inproc::Routed::Gui => Err(Error::new(
                    "in_process_unavailable",
                    "the module did not post it (see its log); there is no mouse path for one state's law, so nothing was sent",
                )),
            },
            Err(e) => Err(e),
        }
    };
    let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
    Ok(
        json!({"receipt":receipt,"in_process":reply,"verification":"posted (the per-state law is not read back yet)"}),
    )
}

/// `force_government` on hoi4_peace_take: the peace conference's force-government demand
/// (peace.rs reads its button, `force_government_action`, among the window's controls): picked
/// with one state of the loser, it turns the country's government to the demander's ideology. The
/// tool drives the take, puppet and release buttons only, so the argument is refused (gap
/// register peace.force_government).
pub(super) fn refuse_unbuilt_args(tool: &str, args: &serde_json::Map<String, Value>) -> Result<()> {
    for (t, arg) in crate::plan_run::UNBUILT_ARGS {
        if *t != tool {
            continue;
        }
        let Some(value) = args.get(*arg) else {
            continue;
        };
        let what = match *arg {
            "organization" => "choosing the military-industrial organisation (the line gets none)",
            "state" => "setting the law of one state (only the default law is set)",
            "replace" => "replacing a chosen doctrine (an occupied slot is refused)",
            "settings" => "the area order's settings toggles (the game's defaults apply)",
            "force_government" => {
                "the force-government demand (take, puppet and release are built)"
            }
            _ => "this argument",
        };
        return Err(Error::new(
            "not_yet_built",
            format!("{tool}: `{arg}` ({value}) is not built yet: {what}; send the call without it"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod receipt_tools {
    /// Every tool the executor may send (plan_run::RECEIPT_TOOLS) is served here, so the list
    /// cannot name a tool this controller does not answer.
    #[test]
    fn every_executor_action_is_a_served_tool() {
        let served: Vec<String> = super::mac_tool_list()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect();
        let missing: Vec<&&str> = crate::plan_run::RECEIPT_TOOLS
            .iter()
            .filter(|n| !served.iter().any(|s| s == **n))
            .collect();
        assert!(missing.is_empty(), "not served: {missing:?}");
    }

    /// Every argument the executor holds back as not built is in the served tool's schema and
    /// refused before input.
    #[test]
    fn every_unbuilt_argument_is_in_the_schema_and_refused() {
        let tools = super::mac_tool_list();
        for (tool, arg) in crate::plan_run::UNBUILT_ARGS {
            let t = tools
                .iter()
                .find(|t| t["name"] == *tool)
                .unwrap_or_else(|| panic!("{tool} not served"));
            assert!(
                t["inputSchema"]["properties"].get(*arg).is_some(),
                "{tool} schema lacks {arg}"
            );
            assert!(t["description"].as_str().unwrap().contains("not yet built"));
            let mut args = serde_json::Map::new();
            args.insert((*arg).to_string(), "x".into());
            let e = super::refuse_unbuilt_args(tool, &args).unwrap_err();
            assert_eq!(e.code, "not_yet_built");
            assert!(super::refuse_unbuilt_args(tool, &serde_json::Map::new()).is_ok());
        }
    }
}
/// Tools that move the map camera; the camera is zoomed back out after them (army tools
/// excepted: their camera stays at unit level until the next other action).
const MAP_TOOLS: &[&str] = &[
    "hoi4_occupation_law",
    "hoi4_army_detach",
    "hoi4_army_create",
    "hoi4_army_assign",
    "hoi4_army_front",
    "hoi4_army_attack",
    "hoi4_army_offensive",
    "hoi4_army_fallback",
    "hoi4_army_area_defense",
    "hoi4_army_move",
    "hoi4_army_split",
    "hoi4_army_merge",
    "hoi4_army_gather",
    "hoi4_construction_add",
    "hoi4_fleet_region",
    "hoi4_naval_invasion",
    "hoi4_air_mission",
    "hoi4_air_rebase",
    "hoi4_peace_take",
];
impl MacClock {
    fn call_inner(&self, process: &dyn Process, name: &str, arguments: &Value) -> Result<Value> {
        if process.identity() != self.process.identity() {
            return Err(Error::new(
                "ownership_changed",
                "Mac controller reader changed",
            ));
        }
        // the tools read the owned live process: a read handed an image says it went around it, so the picture
        // never keeps a section on a fingerprint of reads that were not its input
        if process.is_image() {
            crate::image::note_bypass();
        }
        let process = self.process.as_ref();
        let args = arguments
            .as_object()
            .ok_or_else(|| Error::new("invalid_arguments", "Input arguments must be an object"))?;
        if learn_tools::READS.contains(&name) {
            return learn_tools::store_call(name, args, process, &self.directory);
        }
        if name == "hoi4_daily_governor" {
            return self.daily.call(self, args);
        }
        if name == "hoi4_army_attack" {
            // One call for front + offensive + execute: each step is its own journalled action
            // (request ids <id>:front, :offensive, :execute), the per-call panel reset and zoom
            // restore run once, and the first failing step ends the call with the steps so far.
            allowed(
                args,
                &[
                    "army",
                    "state_id",
                    "front",
                    "offensive",
                    "execute",
                    "request_id",
                    "lease_token",
                ],
            )?;
            let id = string(args, "request_id")?.to_string();
            let step = |flag: &str| args.get(flag).and_then(Value::as_bool).unwrap_or(true);
            let mut done = Vec::new();
            for (flag, tool) in [
                ("front", "hoi4_army_front"),
                ("offensive", "hoi4_army_offensive"),
                ("execute", "hoi4_army_plan"),
            ] {
                if !step(flag) {
                    continue;
                }
                let mut sub = serde_json::Map::new();
                sub.insert("army".into(), args["army"].clone());
                if flag == "execute" {
                    sub.insert("execute".into(), json!(true));
                } else {
                    sub.insert("state_id".into(), args["state_id"].clone());
                }
                sub.insert("request_id".into(), json!(format!("{id}:{flag}")));
                sub.insert("lease_token".into(), args["lease_token"].clone());
                match self.call_inner(process, tool, &Value::Object(sub)) {
                    Ok(v) => done.push(json!({"step": flag, "result": v})),
                    Err(e) => {
                        return Err(Error::new(
                            e.code,
                            format!(
                                "{} failed: {} (steps done before it: {})",
                                flag,
                                e.message,
                                serde_json::to_string(&done).unwrap_or_default()
                            ),
                        ))
                    }
                }
            }
            return Ok(json!({"army": args["army"], "state_id": args["state_id"], "steps": done}));
        }
        if name == "hoi4_country_status" {
            allowed(args, &[])?;
            return country_status::status(process);
        }
        if matches!(
            name,
            "hoi4_resources"
                | "hoi4_production_shortages"
                | "hoi4_industry"
                | "hoi4_economy_detail"
        ) {
            allowed(args, &[])?;
            return read_only_call(process, name);
        }
        if name == "hoi4_diplomacy_state" {
            allowed(args, &[])?;
            return diplomacy_state::state(process);
        }
        if name == faction::INCOMING && !args.contains_key("answer") {
            allowed(args, &["which", "index"])?;
            return faction::incoming_read(process);
        }
        if name == "hoi4_peace_status" {
            allowed(args, &[])?;
            return events::peace_status(process);
        }
        if name == "hoi4_diplomacy_countries" {
            allowed(
                args,
                &[
                    "query",
                    "relation",
                    "faction",
                    "only_with_states",
                    "limit",
                    "offset",
                ],
            )?;
            return diplomacy_state::countries(process, args);
        }
        if name == "hoi4_fleets" {
            allowed(args, &["ships", "fleet"])?;
            return naval::fleets_tool(process, args);
        }
        if name == "hoi4_naval_production_options" {
            allowed(args, &[])?;
            return navalact::production_options(process);
        }
        if name == "hoi4_convoys" {
            allowed(args, &[])?;
            return naval::convoys_tool(process, args);
        }
        if name == "hoi4_stockpile" {
            allowed(args, &["equipment"])?;
            return stockpile::stockpile(process, args);
        }
        if name == "hoi4_air" {
            allowed(args, &["wing"])?;
            return airread::tool(process, args);
        }
        if name == "hoi4_air_regions" {
            allowed(args, &[])?;
            return airact::regions(process);
        }
        if name == "hoi4_designs" {
            allowed(args, &["kind", "custom_only", "detail", "name"])?;
            return designs::tool(process, args);
        }
        if name == "hoi4_doctrines" {
            allowed(args, &["include_catalog"])?;
            return doctrines::doctrines(process, mgmt::flag(args, "include_catalog")?);
        }
        if name == "hoi4_mios" {
            allowed(args, &["tag", "include_all"])?;
            let tag = args.get("tag").map(|_| string(args, "tag")).transpose()?;
            if tag.is_some_and(|t| t.len() != 3 || !t.bytes().all(|b| b.is_ascii_uppercase())) {
                return Err(Error::new(
                    "invalid_arguments",
                    "tag must be three capital letters",
                ));
            }
            return mios::mios(process, tag, mgmt::flag(args, "include_all")?);
        }
        if name == weather::TOOL {
            return weather::call(process, args);
        }
        if name == officer_state::TOOL {
            return officer_state::call(process, args);
        }
        if name == inproc_decisions::TOOL {
            return inproc_decisions::call(process, args);
        }
        if name == defines_read::TOOL {
            return defines_read::call(process, args);
        }
        if name == pockets::TOOL {
            return pockets::call(process, args);
        }
        if name == invasion_gates::TOOL {
            return invasion_gates::call(process, args);
        }
        if name == army_hq::TOOL {
            return army_hq::call(process, args);
        }
        if name == raids::TOOL {
            return raids::call(process, args);
        }
        if name == typed::TOOL {
            return typed::call(process, args);
        }
        if name == landspec::TOOL {
            // land specials (read)
            return landspec::call(process, args);
        }
        if name == navair::TOOL {
            return navair::call(process, args);
        }
        if name == abilities::TOOL && !args.contains_key("trigger") {
            return abilities::call(process, args);
        }
        if name == "hoi4_intelligence" {
            allowed(args, &["include_operations"])?;
            return intelligence::intelligence(process, mgmt::flag(args, "include_operations")?);
        }
        if name == "hoi4_research_extras" {
            allowed(args, &[])?;
            return research_extras::research_extras(process);
        }
        if name == "hoi4_commanders" {
            allowed(args, &[])?;
            return commanders::list(process);
        }
        if name == "hoi4_supply" {
            allowed(args, &["strength_below", "summary", "army"])?;
            let below = match args.get("strength_below") {
                None => 0.7,
                Some(v) => v
                    .as_f64()
                    .filter(|v| (0.0..=1.0).contains(v))
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "strength_below must be 0..1")
                    })?,
            };
            let mut full = supply::report(process, below)?;
            // live c9 READ 1: each division row says where it marches, which plan order holds it and whether it
            // fights (null when unread)
            if args.get("summary").and_then(Value::as_bool) != Some(true) {
                let orders = ui::read(process, armies::division_orders).ok();
                if let Some(rows) = full["divisions"].as_array_mut() {
                    attach_division_orders(rows, orders.as_ref());
                }
            }
            // the hub defines as the running game (and its mods) load them: the executor sizes
            // trucks by these, never by a number of its own
            if let Ok(dir) = mgmt::game_dir(process) {
                let defines = crate::script::cached(&dir, "supply_defines", supply::defines_in);
                if let Some(o) = full.as_object_mut() {
                    o.insert("defines".into(), (*defines).clone());
                }
            }
            // summary:true keeps the per-army rows, totals and short lists (a few KB instead of
            // 40-60 KB of division rows); army:"X" keeps one army's divisions.
            if let Some(army) = args.get("army").and_then(Value::as_str) {
                for key in ["divisions", "below_70", "below_50", "shortages"] {
                    if let Some(list) = full[key].as_array_mut() {
                        list.retain(|d| d["army"] == army);
                    }
                }
                if let Some(list) = full["armies"].as_array_mut() {
                    list.retain(|d| d["army"] == army);
                }
            }
            if args.get("summary").and_then(Value::as_bool) == Some(true) {
                let count = |k: &str| full[k].as_array().map_or(0, Vec::len);
                let counts = json!({"divisions": count("divisions"), "below_70": count("below_70"),
                    "below_50": count("below_50"), "shortages": count("shortages"),
                    "overdrawn_provinces": count("overdrawn_provinces"), "provinces": count("provinces")});
                if let Some(o) = full.as_object_mut() {
                    supply_summary_trim(o);
                    o.insert("counts".into(), counts);
                    o.insert(
                        "summary_note".into(),
                        json!("short lists cut to 10, overdrawn provinces to the 40 worst; call without summary (or with army) for every division"),
                    );
                }
            }
            return Ok(full);
        }
        if name == legibility_tool::TOOL {
            allowed(
                args,
                &["op", "query", "template", "symbol", "styles", "region"],
            )?;
            if args.get("op").and_then(Value::as_str) != Some("show") {
                return legibility_tool::run(process, args);
            }
            // show: the mapping and a screenshot of the window (the same capture as
            // hoi4_screenshot), so the agent sees what the rule chose
            let mut out = legibility_tool::map(process, args)?;
            let mut shot = serde_json::Map::new();
            if let Some(r) = args.get("region") {
                shot.insert("region".into(), r.clone());
            }
            shot.insert("name".into(), json!("legibility"));
            let request = crate::screenshot::request(&shot)?;
            // the screenshot follows hoi4_screenshot's session rule
            let plan = self.plan_path();
            crate::session_mode::guard_test_tool(
                crate::screenshot::TOOL,
                &Value::Object(shot.clone()),
                &self.directory,
                plan.as_deref(),
                None,
            )?;
            const GAME: (u32, u32) = (1920, 1080);
            let image = crate::screenshot::Rgb::from_capture(&self.keys.capture(GAME)?, GAME)?;
            let taken = crate::screenshot::take(&image, &request, &self.directory)?;
            out["screenshot"] = taken["file"].clone();
            out[crate::screenshot::IMAGES_KEY] = taken[crate::screenshot::IMAGES_KEY].clone();
            return Ok(out);
        }
        if name == "hoi4_template_get" {
            allowed(args, &["template"])?;
            let only = match args.get("template") {
                None => None,
                Some(v) => Some(
                    v.as_str()
                        .filter(|s| {
                            !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
                        })
                        .ok_or_else(|| Error::new("invalid_arguments", "Invalid template name"))?,
                ),
            };
            return template_get::get(process, only);
        }
        if name == "hoi4_special_projects" {
            allowed(args, &["rules"])?;
            return special_projects::list(
                process,
                special_projects::rules_arg(args.get("rules"))?,
            );
        }
        if name == "hoi4_reach" {
            allowed(args, &["state_id", "state_ids"])?;
            // gate seat names: {"state_id": n} or {"state_ids": [..]}
            let ids = reach_state_args(args)?;
            return reach_read(process, &ids);
        }
        if name == "hoi4_army_state" {
            allowed(args, &["epoch", "since"])?;
            let epoch = match args.get("epoch") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_str()
                        .filter(|e| {
                            !e.is_empty()
                                && e.len() <= 16
                                && e.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                        .ok_or_else(|| {
                            Error::new(
                                "invalid_arguments",
                                "epoch: the hex id a previous answer gave",
                            )
                        })?,
                ),
            };
            let since = match args.get("since") {
                None | Some(Value::Null) => None,
                Some(v) => Some(v.as_u64().ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "since: the generation a previous answer gave",
                    )
                })?),
            };
            if epoch.is_some() != since.is_some() {
                return Err(Error::new(
                    "invalid_arguments",
                    "give epoch and since together, or neither",
                ));
            }
            // live F37: one call always answers: the module's read (tried up to three times), else the memory reader
            return match inproc_armies::state(epoch, since) {
                Ok(v) => Ok(v),
                Err(cause) => match armies::armies_with(process, None) {
                    Ok(view) => Ok(inproc_armies::fallback_answer(view, &cause)),
                    Err(e) => Err(Error::new(
                        cause.code,
                        format!(
                            "{}; the memory reader also failed: {}: {}",
                            cause.message, e.code, e.message
                        ),
                    )),
                },
            };
        }
        if name == "hoi4_armies" {
            allowed(args, &["threat", "abroad"])?;
            // division ids sent abroad as volunteers (they left the own list): the read walks them too
            if let Some(list) = args.get("abroad").filter(|v| !v.is_null()) {
                let ids: Vec<String> = list
                    .as_array()
                    .filter(|a| a.len() <= 256)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "abroad: up to 256 division ids")
                    })?;
                armies::note_abroad(&ids);
            }
            // bridge c9 slice 4: membership and provinces from the module's one read when the in-process backend is
            // explicit (never under auto before BED-armies passes); the memory reads otherwise
            let pre = inproc_armies::prefetch(crate::game::date_raw(process).ok());
            let mut view = armies::armies_with(process, pre.as_ref())?;
            // live c9 READ 1: per division its march target, plan order and combat (null when unread)
            armies_extras(
                &mut view,
                pre.is_some(),
                ui::read(process, armies::division_orders).ok().as_ref(),
            );
            // the volunteer division ids the reads also walk abroad (sent or named in `abroad`)
            let registered = armies::abroad_ids();
            if !registered.is_empty() {
                view["abroad_registered"] = json!(registered);
                let own = ui::read(process, armies::own_country_ptr).ok();
                view["abroad_walk"] = armies::abroad_walk(own);
            }
            if args.get("threat") == Some(&json!(false)) {
                return Ok(view);
            }
            // Pocket warning per army: the share of the land provinces around its divisions that
            // another country holds (w24: armies were encircled with no warning).
            if let Some(exe) = process.identity().map(|i| i.exe.clone()) {
                if let Ok(dir) = mapdata::game_dir(&exe) {
                    let _ = armies::add_threats(process, &dir, &mut view);
                }
            }
            return Ok(view);
        }
        if name == "hoi4_war_risk" {
            allowed(args, &["country"])?;
            let tag = string(args, "country")?;
            if tag.len() != 3
                || !tag
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            {
                return Err(Error::new(
                    "invalid_arguments",
                    "country must be a three-letter tag",
                ));
            }
            let (joiners, weak) = Self::war_risk(process, tag)?;
            return Ok(
                json!({"country":tag,"would_join":joiners,"borders_not_held":weak,
                "declare_would_be_refused":!weak.is_empty()}),
            );
        }
        if name == "hoi4_alerts" {
            allowed(args, &[])?;
            return alerts::alerts(process);
        }
        if name == "hoi4_war_stats" {
            allowed(args, &["all"])?;
            return war_stats::stats(process, args);
        }
        if name == "hoi4_battles" {
            allowed(args, &["country", "all", "limit", "divisions"])?;
            return battles::battles(process, args);
        }
        if name == "hoi4_occupation" {
            allowed(args, &["scope", "limit"])?;
            let exe = &process
                .identity()
                .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
                .exe;
            let mut out = occupation::occupation(process, &mapdata::game_dir(exe)?, args)?;
            if let Ok((laws, rows)) = occupation_laws(exe, &out) {
                out["laws"] = occlaw::law_rows(&laws, &rows);
                out["laws_source"] = json!("common/occupation_laws of the running game's content in the Default Law list's order; shown: whether the game shows the law to the player (null: its visible trigger reads something no tool reads; the ruling ideology is the history's)");
            }
            return Ok(out);
        }
        if name == "hoi4_wars" {
            allowed(args, &["enemies", "max_states", "states"])?;
            let exe = &process
                .identity()
                .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
                .exe;
            return wars::wars(process, &mapdata::game_dir(exe)?, args);
        }
        if name == "hoi4_intel_ledger" {
            allowed(args, &["tags"])?;
            let tags: Vec<String> = args
                .get("tags")
                .and_then(Value::as_array)
                .map(|t| {
                    t.iter()
                        .filter_map(Value::as_str)
                        .filter(|t| t.len() == 3 && t.chars().all(|c| c.is_ascii_alphanumeric()))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if tags.is_empty() || tags.len() > 64 {
                return Err(Error::new(
                    "invalid_arguments",
                    "tags: 1 to 64 country tags",
                ));
            }
            return inproc_intel::ledger(process, &tags);
        }
        if name == "hoi4_province_controllers" {
            allowed(args, &["provinces", "neighbours"])?;
            let provinces: Vec<i32> = args
                .get("provinces")
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .filter_map(Value::as_i64)
                        .filter(|v| (1..65536).contains(v))
                        .map(|v| v as i32)
                        .collect()
                })
                .unwrap_or_default();
            if provinces.is_empty() || provinces.len() > 2048 {
                return Err(Error::new(
                    "invalid_arguments",
                    "provinces: 1 to 2048 province ids",
                ));
            }
            let exe = &process
                .identity()
                .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
                .exe;
            let with = args
                .get("neighbours")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            return wars::province_controllers_read(
                process,
                &mapdata::game_dir(exe)?,
                &provinces,
                with,
            );
        }
        if name == "hoi4_province_graph" {
            allowed(args, &["states"])?;
            let states: Vec<i32> = args
                .get("states")
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .filter_map(Value::as_i64)
                        .filter(|v| (1..4096).contains(v))
                        .map(|v| v as i32)
                        .collect()
                })
                .unwrap_or_default();
            if states.is_empty() || states.len() > 128 {
                return Err(Error::new(
                    "invalid_arguments",
                    "states must list 1..128 state ids",
                ));
            }
            let exe = &process
                .identity()
                .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
                .exe;
            let dir = mapdata::game_dir(exe)?;
            let neighbours = wars::province_neighbours(&dir)?;
            // terrain, rivers, forts and special crossings (map files); the graph stands without them
            let terrain = terrain::map_terrain(&dir);
            let terrain = terrain.map_err(|e| json!(e));
            return Ok(province_graph_answer(
                &states,
                &|state| mapdata::state_provinces(&dir, state).ok(),
                &neighbours,
                terrain.as_deref(),
            ));
        }
        if matches!(
            name,
            "hoi4_front_plan" | "hoi4_encirclement_candidates" | "hoi4_war_goal_targets"
        ) {
            allowed(
                args,
                &["enemy", "enemies", "max_axes", "max_gap", "limit", "host"],
            )?;
            if name != "hoi4_encirclement_candidates" && args.contains_key("host") {
                return Err(Error::new(
                    "invalid_arguments",
                    "host is taken by hoi4_encirclement_candidates only",
                ));
            }
            let exe = &process
                .identity()
                .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
                .exe;
            let dir = mapdata::game_dir(exe)?;
            return match name {
                "hoi4_front_plan" => front_plan::front_plan_tool(process, &dir, args),
                "hoi4_encirclement_candidates" => {
                    front_plan::encirclement_tool(process, &dir, args)
                }
                _ => front_plan::war_goal_tool(process, &dir, args),
            };
        }
        if name == "hoi4_events" {
            allowed(args, &[])?;
            return events::list(process);
        }
        if name == "hoi4_army_assign_plan" {
            allowed(args, &["state_id", "army"])?;
            let state = args
                .get("state_id")
                .and_then(Value::as_i64)
                .filter(|v| (1..4096).contains(v))
                .ok_or_else(|| Error::new("invalid_arguments", "state_id must be 1..4095"))?
                as i32;
            let army = args.get("army").and_then(Value::as_str);
            let view = armies::armies(process)?;
            return Ok(armies::plan_assign(&view, state, army, armies::ARMY_CAP)?.to_json());
        }
        if name == "hoi4_states" {
            allowed(
                args,
                &[
                    "query",
                    "ids",
                    "owned_only",
                    "min_free_slots",
                    "building",
                    "min_level",
                    "max_level",
                    "resource",
                    "sort",
                    "limit",
                    "offset",
                ],
            )?;
            let table = state_table::Query::from_args(args)?;
            let query = string(args, "query")?;
            if query.len() > 64 || query.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid state query"));
            }
            let exe = &process
                .identity()
                .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
                .exe;
            return states::lookup(process, &mapdata::game_dir(exe)?, query, table.as_ref());
        }
        if name == "hoi4_division_templates" {
            allowed(args, &[])?;
            process.begin_snapshot()?;
            let r = crate::memory::Reader::new(process);
            let image = process.image_base();
            let names = deployment::templates(&r, image)?;
            let rows = names
                .iter()
                .map(|n| Ok(json!({"template":n,"queued_lines":deployment::queued(&r, image, n)?})))
                .collect::<Result<Vec<_>>>()?;
            process.check()?;
            return Ok(json!({"templates":rows}));
        }
        if crate::test_tools::handles(name) {
            return self.test_tool(process, name, args);
        }
        // the second Control: a clock write the module serves never waits on, and is never refused because of,
        // an input tool holding `state` (measured live: 4 speed writes refused input_busy after 3.2 s, the rest 0.5-1.8 s late)
        if name == "hoi4_time" && input_gate::applies(name, args) && !self.receipts.blocked() {
            self.daily.input_check()?;
            if let Some(answer) = self.lane.write(process, args) {
                return answer;
            }
        }
        // the module lane: an order the module serves runs beside the controller, never behind an input order
        // (order_lane.rs); None = it needs the controller (no module route, a retry, no lease copy yet)
        let lane_answer = match name {
            "hoi4_research_start" => {
                order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                    c.order_research_start(p, n, a, ctl)
                })
            }
            "hoi4_production_add" | "hoi4_production_set" => {
                order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                    c.order_production(p, n, a, ctl)
                })
            }
            "hoi4_event_choose" => order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                c.order_event_choose(p, n, a, ctl)
            }),
            "hoi4_decision_take" => {
                order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                    c.order_decision_take(p, n, a, ctl)
                })
            }
            "hoi4_construction_add" => {
                order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                    c.order_construction_add(p, n, a, ctl)
                })
            }
            // an army's orders by the module's commands (move, detach, assign, plan) never wait behind an input order's UI run; its mouse
            // steps (halt, whole-army move, no module route) stand aside to the controller before anything is sent
            "hoi4_army_move" => order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                c.order_army_move(p, n, a, ctl)
            }),
            "hoi4_army_detach" => order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                c.order_army_detach(p, n, a, ctl)
            }),
            "hoi4_army_assign" => order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                c.order_army_assign(p, n, a, ctl)
            }),
            "hoi4_army_plan" => order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                c.order_army_plan(p, n, a, ctl)
            }),
            // a new army, training lines and a wing's mission or rebase by the module's commands: never queued for
            // the shared input behind a screen-driven order (a recorded war: train input_busy after 8 s, a create 7 s)
            "hoi4_army_create" => order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                c.order_army_create(p, n, a, ctl)
            }),
            "hoi4_train" => order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                c.order_train(p, n, a, ctl)
            }),
            "hoi4_air_mission" | "hoi4_air_rebase" => {
                order_lane::run(self, process, name, args, |c, p, n, a, ctl| {
                    c.order_air(p, n, a, ctl)
                })
            }
            _ => None,
        };
        if let Some(answer) = lane_answer {
            return answer;
        }
        // a picture's look at a posted order never waits for an input order's UI run: it is looked at again on the
        // next picture (crate::image_route::judge_pending)
        if crate::image::look_may_skip()
            && args
                .get("request_id")
                .and_then(Value::as_str)
                .is_some_and(|id| self.receipts.posted(id).is_some())
            && matches!(
                self.state.try_lock(),
                Err(std::sync::TryLockError::WouldBlock)
            )
        {
            return Ok(
                json!({"status": "Posted", "look_skipped": "the input controller is held by an input order"}),
            );
        }
        let mut state = self.hold()?;
        if input_gate::applies(name, args) {
            if lock_journal(&state.journal)?.blocks_game(&state.guard.epoch.game) {
                // A clock request left open (the game was unreadable when it ran, or a server
                // stopped mid-key) settles from one fresh read before it can block anything.
                let Control { guard, journal, .. } = &mut *state;
                let epoch = guard.epoch.clone();
                let _ = lock_journal(journal)?.settle_open(&epoch, &mut || guard.observe(process));
            }
            input_gate::check_in(
                &*lock_journal(&state.journal)?,
                &state.actions,
                &state.guard.epoch.game,
                name == "hoi4_time",
                args.get("request_id").and_then(Value::as_str),
                journal::domain_of(name),
            )?;
        }
        let Control {
            guard,
            authority,
            journal,
            actions,
        } = &mut *state;
        // c10, TESTS ONLY: a save loaded while this server runs moves the controller to the loaded game (Guard's
        // rebase); the lease held under the old epoch follows, so the holder keeps acting without a new lease
        if guard.testing {
            let _ = guard.observe_context(process);
            if let Some(old) = guard.rebased_from.take() {
                authority.follow_load(&old, guard.epoch.clone());
            }
        }
        // Tools built offline from the GUI definitions (all validated:false); see kit.rs.
        if fleetops::handles(name) || faction::handles(name) || name == invasion::TOOL {
            let env = kit::Env {
                process,
                keys: &self.keys,
                guard,
                authority: &*authority,
                actions,
            };
            return if fleetops::handles(name) {
                fleetops::call(name, args, env)
            } else if name == invasion::TOOL {
                invasion::call(args, env)
            } else {
                faction::call(name, args, env)
            };
        }
        if name == learn_tools::ACT {
            return learn_tools::act(args, process, &self.keys, guard, authority, actions);
        }
        if name == raids::ACT {
            return raids::act(args, process, guard, authority, actions);
        }
        if name == typed::ACT {
            return typed::act(args, process, guard, authority, actions);
        }
        if name == landspec::ACT {
            // land specials (act)
            return landspec::act(args, process, guard, authority, actions);
        }
        if name == navair::ACT {
            return navair::act(args, process, guard, authority, actions);
        }
        if name == abilities::TOOL {
            // `trigger` uses the ability (module family `ability`); the read returned above
            return abilities::trigger(args, process, guard, authority, actions);
        }
        if mio_act::TOOLS.contains(&name) {
            return mio_act::call(name, args, process, &self.keys, guard, authority, actions);
        }
        if leader_act::TOOLS.contains(&name) {
            return leader_act::call(name, args, process, &self.keys, guard, authority, actions);
        }
        if name == "hoi4_agency_upgrade" && args.contains_key("decryption") {
            // the agency's cipher work through the module's decrypt family (no mouse path;
            // HOI4_BACKEND=inprocess until S33-DECRYPT passes)
            return inproc_decrypt::act(args, process, guard, authority, actions);
        }
        if agency_act::TOOLS.contains(&name) {
            return agency_act::call(name, args, process, &self.keys, guard, authority, actions);
        }
        if operation_act::TOOLS.contains(&name) {
            return operation_act::call(name, args, process, &self.keys, guard, authority, actions);
        }
        if name == "hoi4_doctrine_adopt" {
            return doctrine_act::call(args, process, &self.keys, guard, authority, actions);
        }
        if name == "hoi4_officer_corps" {
            return doctrine_act::officer_call(
                args, process, &self.keys, guard, authority, actions,
            );
        }
        if name == "hoi4_construction_find_open" {
            allowed(
                args,
                &["building_id", "state_id", "request_id", "lease_token"],
            )?;
            let key = string(args, "building_id")?;
            crate::construction::controls::validate_key(key)?;
            let state_id = crate::construction::find_view::validate_state_id(
                args.get("state_id")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "state_id must be an integer")
                    })?,
            )?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let request = construction_find_open::Request { id, key, state_id };
            // A prior Verified receipt is historical: no fresh campaign payload
            // or input can settle or replace it. Lease and epoch remain required.
            if let Some(receipt) =
                construction_find_open::historical_receipt(&request, &epoch, actions)?
            {
                return Ok(receipt);
            }
            let expected = guard.observe_context(process)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(12))
                    .min(lease_end)
                    .min(self.find_open_until.unwrap_or_else(Instant::now)),
                stop: None,
            };
            return construction_find_open::run(
                self.construction_find_open,
                request,
                &epoch,
                actions,
                &fence,
                &self.keys,
            );
        }
        if name == "hoi4_construction_clear_selection" {
            allowed(
                args,
                &["building_id", "state_id", "request_id", "lease_token"],
            )?;
            let key = string(args, "building_id")?;
            crate::construction::controls::validate_key(key)?;
            let state_id = crate::construction::find_view::validate_state_id(
                args.get("state_id")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "state_id must be an integer")
                    })?,
            )?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let request = construction_cancel::Request { id, key, state_id };
            // A prior Verified receipt is historical: no fresh campaign payload
            // or input can settle or replace it. Lease and epoch remain required.
            if let Some(receipt) =
                construction_cancel::historical_receipt(&request, &epoch, actions)?
            {
                return Ok(receipt);
            }
            let expected = guard.observe_context(process)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(12))
                    .min(lease_end)
                    .min(self.cancellation_until.unwrap_or_else(Instant::now)),
                stop: None,
            };
            return construction_cancel::run(
                self.construction_cancellation,
                request,
                &epoch,
                actions,
                &fence,
                &self.keys,
            );
        }
        if name == "hoi4_construction_place" {
            allowed(
                args,
                &["building_id", "state_id", "request_id", "lease_token"],
            )?;
            let key = string(args, "building_id")?;
            crate::construction::controls::validate_key(key)?;
            let state_id = crate::construction::find_view::validate_state_id(
                args.get("state_id")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "state_id must be an integer")
                    })?,
            )?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(12))
                    .min(lease_end)
                    .min(self.placement_until.unwrap_or_else(Instant::now)),
                stop: None,
            };
            return construction_place::run(
                self.construction_placement,
                construction_place::Request { id, key, state_id },
                &epoch,
                actions,
                &fence,
                &self.keys,
            );
        }
        if name == "hoi4_construction_find_state" {
            allowed(
                args,
                &["building_id", "state_id", "request_id", "lease_token"],
            )?;
            let key = string(args, "building_id")?;
            crate::construction::controls::validate_key(key)?;
            let state_id = crate::construction::find_view::validate_state_id(
                args.get("state_id")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "state_id must be an integer")
                    })?,
            )?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(12)).min(lease_end),
                stop: None,
            };
            return construction_find::run(
                self.construction_navigation,
                construction_find::Request { id, key, state_id },
                &epoch,
                actions,
                &fence,
                &self.keys,
            );
        }
        if name == "hoi4_construction_select" {
            allowed(
                args,
                &["building_id", "state_id", "request_id", "lease_token"],
            )?;
            let key = string(args, "building_id")?;
            crate::construction::controls::validate_key(key)?;
            let state_id = crate::construction::find_view::validate_state_id(
                args.get("state_id")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "state_id must be an integer")
                    })?,
            )?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(12)).min(lease_end),
                stop: None,
            };
            return construction_select::run(
                self.construction_selection,
                construction_select::Request { id, key, state_id },
                &epoch,
                actions,
                &fence,
                &self.keys,
            );
        }
        if name == "hoi4_construction_open" {
            allowed(args, &["request_id", "lease_token", "already_open_only"])?;
            let mode = construction_open::Mode::parse(args.get("already_open_only"))?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(12)).min(lease_end),
                stop: None,
            };
            return construction_open::run(
                self.construction_panel,
                mode,
                id,
                &epoch,
                actions,
                &fence,
                &self.keys,
            );
        }
        if name == "hoi4_input_lease" {
            let op = string(args, "op")?;
            let seconds = args.get("seconds").and_then(Value::as_u64).unwrap_or(300);
            if !(30..=900).contains(&seconds) {
                return Err(Error::new(
                    "invalid_arguments",
                    "Lease seconds must be 30..900",
                ));
            }
            let epoch = guard.observe(process)?.epoch;
            return match op {
                "acquire" => {
                    allowed(args, &["op", "holder", "seconds"])?;
                    let token = nonce()?;
                    let holder = string(args, "holder")?;
                    // a session outside a campaign (testing or play) takes any client name; a
                    // campaign keeps its controller
                    if crate::session_mode::of(self.plan_path().as_deref()).kind
                        != crate::session_mode::Kind::Campaign
                    {
                        authority.adopt_holder(holder, std::time::Instant::now())?;
                    }
                    authority.acquire(holder, token.clone(), seconds, &epoch)?;
                    // The server's own date watcher acts only under this lease.
                    self.daily.arm_date_stop(self, &token, &epoch);
                    Ok(json!({"lease_token":token,"epoch":epoch,"seconds":seconds}))
                }
                "renew" => {
                    allowed(args, &["op", "lease_token", "seconds"])?;
                    authority.renew(string(args, "lease_token")?, seconds, &epoch)?;
                    Ok(json!({"renewed":true,"seconds":seconds}))
                }
                "release" => {
                    allowed(args, &["op", "lease_token"])?;
                    authority.release(string(args, "lease_token")?, &epoch)?;
                    self.daily.disarm_date_stop();
                    Ok(json!({"released":true}))
                }
                "status" => {
                    allowed(args, &["op"])?;
                    let (holder, remaining) = authority.status();
                    Ok(
                        json!({"holder":holder,"remaining_seconds":remaining.as_secs_f64(),"epoch":epoch}),
                    )
                }
                _ => Err(Error::new("invalid_arguments", "Unknown lease operation")),
            };
        }
        if name == "hoi4_special_projects_panel" {
            allowed(args, &["facility_id", "rules", "lease_token"])?;
            let facility = special_projects::facility_arg(args.get("facility_id"))?;
            let with_rules = special_projects::rules_arg(args.get("rules"))?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            self.keys.preflight()?;
            return special_projects::panel(process, &self.keys, facility, with_rules);
        }
        if name == "hoi4_special_project_assign" {
            allowed(
                args,
                &[
                    "facility_id",
                    "scientist",
                    "project",
                    "request_id",
                    "lease_token",
                ],
            )?;
            let facility = special_projects::facility_arg(args.get("facility_id"))?
                .ok_or_else(|| Error::new("invalid_arguments", "facility_id is required"))?;
            let scientist = special_projects::name_arg(args.get("scientist"), "scientist")?;
            let project = special_projects::key_arg(args.get("project"))?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(12)).min(lease_end),
                stop: None,
            };
            let check_input = || fence.input_check();
            let bounded_keys = self.keys.guarded(&fence, &check_input)?;
            let process: &dyn Process = &fence;
            let retry = actions.receipt_exists(id);
            let before = special_projects::snapshot(process)?;
            let plan = if retry {
                // A retry only settles or replays its receipt; it never refuses on new state.
                special_projects::plan(&before, facility, scientist, project).ok()
            } else {
                Some(special_projects::plan(
                    &before, facility, scientist, project,
                )?)
            };
            // in process (family `projects`): the tab's own commands for the objects of the game's lists
            let mut sp_route = if retry {
                None
            } else {
                inproc::route("projects")
            };
            let sp_posts = match (sp_route.as_ref(), plan.as_ref()) {
                (Some(_), Some(p)) => special_projects::objects(process)
                    .ok()
                    .and_then(|o| inproc_projects::assign_posts(&o, p).ok().flatten()),
                _ => None,
            };
            if sp_posts.is_none() {
                sp_route = None;
            }
            if !retry && sp_route.is_none() {
                bounded_keys.preflight()?;
            }
            let sp_posted: std::cell::Cell<Option<Instant>> = std::cell::Cell::new(None);
            let action = json!({
                "kind": "special_project_assign",
                "facility_id": facility,
                "scientist": scientist,
                "project": project,
            });
            let slots_before = special_projects::Slots::of(&before, facility);
            let (want_scientist, want_project) =
                special_projects::wanted(&before, scientist, project);
            let keys = &bounded_keys;
            let mut sp_reply: Option<Value> = None;
            let mut settle = || {
                let now = special_projects::slots(process, facility)?;
                let detail = json!({
                    "facility_id": facility,
                    "scientist_character_id": now.and_then(|s| s.scientist),
                    "project_template_id": now.and_then(|s| s.project),
                });
                let verdict = settle::special_project(
                    slots_before.unwrap_or(special_projects::Slots::EMPTY),
                    now,
                    want_scientist,
                    want_project,
                );
                let early = sp_posted
                    .get()
                    .is_some_and(|t| t.elapsed() < inproc::IPC_SETTLE);
                Ok(if early && verdict != settle::Verdict::Reached {
                    journal::Outcome::Unknown
                } else if retry && verdict == settle::Verdict::Unchanged {
                    // A retry's own before-snapshot proves nothing about the first attempt.
                    journal::Outcome::Diverged(detail)
                } else {
                    verdict.outcome(detail)
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let plan = plan.as_ref().ok_or_else(|| {
                    Error::new(
                        "action_uncertain",
                        "A retried request is never dispatched again",
                    )
                })?;
                if let (Some(ch), Some(posts)) = (sp_route.as_mut(), sp_posts.as_ref()) {
                    if let Some(r) = inproc_projects::post_all(ch, posts)? {
                        sp_posted.set(Some(Instant::now()));
                        sp_reply = Some(json!(r));
                        return Ok(());
                    }
                    keys.preflight()?;
                }
                special_projects::assign(process, keys, plan)
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(with_inproc(receipt, sp_reply));
        }
        if name == "hoi4_special_project_stop" || name == "hoi4_special_project_unassign" {
            let stopping = name == "hoi4_special_project_stop";
            allowed(args, &["facility_id", "request_id", "lease_token"])?;
            let facility = special_projects::facility_arg(args.get("facility_id"))?
                .ok_or_else(|| Error::new("invalid_arguments", "facility_id is required"))?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(12)).min(lease_end),
                stop: None,
            };
            let check_input = || fence.input_check();
            let bounded_keys = self.keys.guarded(&fence, &check_input)?;
            let process: &dyn Process = &fence;
            let retry = actions.receipt_exists(id);
            let before = special_projects::snapshot(process)?;
            if !retry {
                if stopping {
                    special_projects::plan_stop(&before, facility)?;
                } else {
                    special_projects::plan_unassign(&before, facility)?;
                }
            }
            // in process (family `projects`)
            let mut sp_route = if retry {
                None
            } else {
                inproc::route("projects")
            };
            let sp_post = match sp_route.as_ref() {
                Some(_) => special_projects::objects(process).ok().and_then(|o| {
                    if stopping {
                        inproc_projects::stop_post(&before, &o, facility)
                    } else {
                        inproc_projects::unassign_post(&before, &o, facility)
                    }
                    .ok()
                    .flatten()
                }),
                None => None,
            };
            if sp_post.is_none() {
                sp_route = None;
            }
            if !retry && sp_route.is_none() {
                bounded_keys.preflight()?;
            }
            let sp_posted: std::cell::Cell<Option<Instant>> = std::cell::Cell::new(None);
            let mut sp_reply: Option<Value> = None;
            let sp_early = || {
                sp_posted
                    .get()
                    .is_some_and(|t| t.elapsed() < inproc::IPC_SETTLE)
            };
            let slots_before = special_projects::Slots::of(&before, facility);
            let action = json!({
                "kind": if stopping { "special_project_stop" } else { "special_project_unassign" },
                "facility_id": facility,
            });
            let keys = &bounded_keys;
            let mut settle = || {
                if stopping {
                    let now = special_projects::stop_view(process, facility)?;
                    let detail = json!({
                        "facility_id": facility,
                        "project_template_id": now.and_then(|n| n.0),
                        "stopping": now.map(|n| n.1),
                    });
                    let verdict = settle::special_stop(slots_before.and_then(|s| s.project), now);
                    Ok(if sp_early() && verdict != settle::Verdict::Reached {
                        journal::Outcome::Unknown
                    } else if retry && verdict == settle::Verdict::Unchanged {
                        journal::Outcome::Diverged(detail)
                    } else {
                        verdict.outcome(detail)
                    })
                } else {
                    let now = special_projects::slots(process, facility)?;
                    let detail = json!({
                        "facility_id": facility,
                        "scientist_character_id": now.and_then(|s| s.scientist),
                    });
                    let verdict =
                        settle::special_unassign(slots_before.and_then(|s| s.scientist), now);
                    Ok(if sp_early() && verdict != settle::Verdict::Reached {
                        journal::Outcome::Unknown
                    } else if retry && verdict == settle::Verdict::Unchanged {
                        journal::Outcome::Diverged(detail)
                    } else {
                        verdict.outcome(detail)
                    })
                }
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if retry {
                    return Err(Error::new(
                        "action_uncertain",
                        "A retried request is never dispatched again",
                    ));
                }
                if let (Some(ch), Some(post)) = (sp_route.as_mut(), sp_post.as_ref()) {
                    if let Some(r) = inproc_projects::post_all(ch, std::slice::from_ref(post))? {
                        sp_posted.set(Some(Instant::now()));
                        sp_reply = Some(json!(r));
                        return Ok(());
                    }
                    keys.preflight()?;
                }
                if stopping {
                    special_projects::stop(process, keys, facility)
                } else {
                    special_projects::unassign(process, keys, facility)
                }
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(with_inproc(receipt, sp_reply));
        }
        if name == "hoi4_design_options" {
            allowed(
                args,
                &["kind", "base", "slot", "measure_costs", "lease_token"],
            )?;
            let kind = design_edit::kind_arg(args)?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let Some(base) = args.get("base") else {
                return design_edit::options_listing(process, kind);
            };
            let base = design_edit::base_arg(base)?;
            let slot = match args.get("slot") {
                None => None,
                Some(v) => Some(
                    v.as_str()
                        .filter(|s| {
                            !s.is_empty()
                                && s.len() <= 64
                                && s.bytes().all(|b| {
                                    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'
                                })
                        })
                        .ok_or_else(|| Error::new("invalid_arguments", "Invalid slot name"))?,
                ),
            };
            let measure = args
                .get("measure_costs")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(240)).min(lease_end),
                stop: None,
            };
            let check_input = || fence.input_check();
            let bounded_keys = self.keys.guarded(&fence, &check_input)?;
            let process: &dyn Process = &fence;
            bounded_keys.preflight()?;
            return design_edit::options(process, &bounded_keys, kind, &base, slot, measure);
        }
        if name == "hoi4_design_obsolete" || name == "hoi4_design_set_production" {
            let obsolete = name == "hoi4_design_obsolete";
            if obsolete {
                allowed(args, &["design", "obsolete", "request_id", "lease_token"])?;
            } else {
                allowed(
                    args,
                    &[
                        "line",
                        "design",
                        "accept_progress_loss",
                        "organization",
                        "request_id",
                        "lease_token",
                    ],
                )?;
                refuse_unbuilt_args(name, args)?;
            }
            let design = design_arg(
                process,
                args.get("design").ok_or_else(|| {
                    Error::new("invalid_arguments", "design is required (id or name)")
                })?,
            )?;
            let want_obsolete = match args.get("obsolete") {
                None => true,
                Some(v) if obsolete => v
                    .as_bool()
                    .ok_or_else(|| Error::new("invalid_arguments", "obsolete must be a boolean"))?,
                Some(_) => {
                    return Err(Error::new(
                        "invalid_arguments",
                        "obsolete applies to hoi4_design_obsolete",
                    ))
                }
            };
            let line = if obsolete {
                0
            } else {
                let raw = args.get("line").and_then(Value::as_u64).ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "line must be a line index (hoi4_production_lines) or a line handle",
                    )
                })?;
                // A small number is the line's index (as hoi4_production_lines numbers it):
                // resolved to its handle here so a retried request settles the same line.
                if raw < 4096 {
                    production::lines(process)?
                        .get(raw as usize)
                        .map(|l| l.handle)
                        .ok_or_else(|| {
                            Error::new("line_unknown", format!("No own production line {raw}"))
                        })?
                } else {
                    raw
                }
            };
            let accept = args
                .get("accept_progress_loss")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(90)).min(lease_end),
                stop: None,
            };
            let check_input = || fence.input_check();
            let bounded_keys = self.keys.guarded(&fence, &check_input)?;
            let process: &dyn Process = &fence;
            let retry = actions.receipt_exists(id);
            let keys = &bounded_keys;
            if obsolete {
                let all = designs::read_all(process)?;
                let before = all
                    .iter()
                    .find(|d| d.variant.id == design)
                    .map(|d| d.variant.obsolete);
                let found = if retry {
                    all.iter().find(|d| d.variant.id == design).cloned()
                } else {
                    let d = design_edit::plan_obsolete(&all, design, want_obsolete)?.clone();
                    bounded_keys.preflight()?;
                    Some(d)
                };
                let Some(found) = found else {
                    return Err(Error::new(
                        "design_unknown",
                        format!("No own design {design}"),
                    ));
                };
                let action =
                    json!({"kind":"design_obsolete","design":design,"obsolete":want_obsolete});
                let info = std::cell::RefCell::new(Value::Null);
                let mut settle = || {
                    let now = design_edit::obsolete_flag(process, design)?;
                    let detail = json!({"design":design,"obsolete":now});
                    let verdict = design_edit::settle_obsolete(
                        before.unwrap_or(!want_obsolete),
                        now,
                        want_obsolete,
                    );
                    Ok(verdict.outcome(detail))
                };
                let mut dispatch = || {
                    authority.authorize(token, &epoch)?;
                    if retry {
                        return Err(Error::new(
                            "action_uncertain",
                            "A retried request is never dispatched again",
                        ));
                    }
                    *info.borrow_mut() =
                        design_edit::obsolete_apply(process, keys, &found, want_obsolete)?;
                    Ok(())
                };
                let receipt =
                    actions.execute_with(id, &epoch, action, &mut settle, &mut dispatch, true)?;
                return Ok(json!({"receipt":receipt,"designer":*info.borrow()}));
            }
            let all = designs::read_all(process)?;
            let lines = production::lines(process)?;
            let change = if retry {
                design_edit::LineChange {
                    handle: line,
                    design,
                    from_design: None,
                    naval: false,
                }
            } else {
                let c = design_edit::plan_set_production(&lines, &all, line, design, accept)?;
                bounded_keys.preflight()?;
                c
            };
            let action = json!({"kind":"design_set_production","line":line,"design":design});
            let info = std::cell::RefCell::new(Value::Null);
            let mut settle = || {
                let all = designs::read_all(process)?;
                let detail = json!({"line":line,"design":design});
                Ok(design_edit::settle_set_production(&all, &change).outcome(detail))
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if retry {
                    return Err(Error::new(
                        "action_uncertain",
                        "A retried request is never dispatched again",
                    ));
                }
                *info.borrow_mut() = design_edit::set_production_apply(process, keys, &change)?;
                Ok(())
            };
            let receipt =
                actions.execute_with(id, &epoch, action, &mut settle, &mut dispatch, true)?;
            return Ok(json!({"receipt":receipt,"change":*info.borrow()}));
        }
        if name == "hoi4_design_create" {
            allowed(
                args,
                &[
                    "kind",
                    "base",
                    "upgrades",
                    "modules",
                    "name",
                    "request_id",
                    "lease_token",
                ],
            )?;
            let input = design_edit::Input {
                kind: design_edit::kind_arg(args)?,
                base: design_edit::base_arg(
                    args.get("base")
                        .ok_or_else(|| Error::new("invalid_arguments", "base is required"))?,
                )?,
                upgrades: match args.get("upgrades") {
                    Some(v) => design_edit::upgrades_arg(v)?,
                    None => Default::default(),
                },
                modules: match args.get("modules") {
                    Some(v) => design_edit::modules_arg(v)?,
                    None => Default::default(),
                },
                name: design_edit::name_arg(args.get("name"))?,
            };
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            // A design with several steps takes about a minute of ordinary clicks; the
            // deadline is fixed up front and never renewed.
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(240)).min(lease_end),
                stop: None,
            };
            let check_input = || fence.input_check();
            let bounded_keys = self.keys.guarded(&fence, &check_input)?;
            let process: &dyn Process = &fence;
            let retry = actions.receipt_exists(id);
            let catalogue = design_edit::catalogue(process)?;
            let planned = design_edit::plan(&input, &catalogue, id, retry)?;
            if !retry {
                bounded_keys.preflight()?;
            }
            let action = json!({
                "kind": "design_create",
                "design_kind": input.kind,
                "base": planned.base_id,
                "upgrades": input.upgrades,
                "modules": input.modules,
                "name": planned.want.name,
            });
            let info = std::cell::RefCell::new(Value::Null);
            let keys = &bounded_keys;
            let mut settle = || {
                let now = designs::read_all(process)?;
                let verdict = if retry {
                    design_edit::settle_retry(&now, &planned.want)
                } else {
                    design_edit::settle_create(&planned.before_ids, &now, &planned.want)
                };
                let detail = json!({"design_name":planned.want.name,"base":planned.base_id});
                Ok(if retry && verdict == settle::Verdict::Unchanged {
                    journal::Outcome::Diverged(detail)
                } else {
                    verdict.outcome(detail)
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if retry {
                    return Err(Error::new(
                        "action_uncertain",
                        "A retried request is never dispatched again",
                    ));
                }
                *info.borrow_mut() = design_edit::apply(process, keys, &planned, input.kind)?;
                Ok(())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            let all = designs::read_all(process)?;
            let saved = all
                .iter()
                .find(|d| {
                    !planned.before_ids.contains(&d.variant.id)
                        && design_edit::matches_want(d, &planned.want)
                })
                .or_else(|| {
                    all.iter()
                        .find(|d| design_edit::matches_want(d, &planned.want))
                });
            let row = saved.map_or(Value::Null, |d| design_edit::design_row(&all, d.variant.id));
            return Ok(json!({"receipt":receipt,"designer":*info.borrow(),"design":row}));
        }
        if name == "hoi4_template_options" {
            allowed(args, &["lease_token"])?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            self.keys.preflight()?;
            let content = mapdata::game_dir(&epoch.game.exe).ok();
            return template_edit::options(process, &self.keys, content.as_deref());
        }
        if matches!(
            name,
            "hoi4_template_create"
                | "hoi4_template_edit"
                | "hoi4_template_rename"
                | "hoi4_template_delete"
        ) {
            let kind = &name["hoi4_template_".len()..];
            match kind {
                "create" => allowed(
                    args,
                    &[
                        "name",
                        "regiments",
                        "support",
                        "regimental_support",
                        "priority",
                        "request_id",
                        "lease_token",
                    ],
                )?,
                "edit" => allowed(
                    args,
                    &[
                        "template",
                        "regiments",
                        "support",
                        "regimental_support",
                        "priority",
                        "new_name",
                        "allow_in_use",
                        "request_id",
                        "lease_token",
                    ],
                )?,
                "rename" => allowed(args, &["template", "new_name", "request_id", "lease_token"])?,
                _ => allowed(args, &["template", "request_id", "lease_token"])?,
            }
            refuse_unbuilt_args(name, args)?;
            let existing = if kind == "create" {
                None
            } else {
                Some(string(args, "template")?)
            };
            if existing
                .is_some_and(|t| t.is_empty() || t.len() > 128 || t.chars().any(char::is_control))
            {
                return Err(Error::new("invalid_arguments", "Invalid template name"));
            }
            let input = template_edit::Input {
                existing,
                name: match kind {
                    "create" => Some(
                        template_edit::name_arg(args.get("name"), "name")?
                            .ok_or_else(|| Error::new("invalid_arguments", "name is required"))?,
                    ),
                    "edit" | "rename" => template_edit::name_arg(args.get("new_name"), "new_name")?,
                    _ => None,
                },
                regiments: match args.get("regiments") {
                    Some(v) => Some(template_edit::parse_regiments(v)?),
                    None if kind == "create" => {
                        return Err(Error::new("invalid_arguments", "regiments is required"))
                    }
                    None => None,
                },
                support: match args.get("support") {
                    Some(v) => Some(template_edit::parse_support(v)?),
                    None if kind == "create" => Some(Vec::new()),
                    None => None,
                },
                regimental: args
                    .get("regimental_support")
                    .map(template_edit::parse_regimental)
                    .transpose()?,
                regimental_min: args
                    .get("regimental_support")
                    .and_then(|_| mgmt::game_dir(process).ok())
                    .and_then(|d| {
                        std::fs::read_to_string(d.join("common/defines/00_defines.lua")).ok()
                    })
                    .and_then(|t| template_edit::regimental_required(&t)),
                priority: template_edit::priority_arg(args.get("priority"))?,
                allow_in_use: args
                    .get("allow_in_use")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            if kind == "rename" && input.name.is_none() {
                return Err(Error::new("invalid_arguments", "new_name is required"));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            // A template with ten battalions takes about a minute of ordinary clicks; the
            // deadline is fixed up front and never renewed.
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(180)).min(lease_end),
                stop: None,
            };
            let check_input = || fence.input_check();
            let bounded_keys = self.keys.guarded(&fence, &check_input)?;
            let process: &dyn Process = &fence;
            let retry = actions.receipt_exists(id);
            if kind == "delete" {
                let template = existing.unwrap_or_default();
                let before = if retry {
                    template_edit::layouts(process)?
                        .into_iter()
                        .find(|l| l.name == template)
                } else {
                    let (before, _) = template_edit::plan_delete(process, template)?;
                    bounded_keys.preflight()?;
                    Some(before)
                };
                let action = json!({"kind":"template_delete","template":template});
                let keys = &bounded_keys;
                let mut settle = || {
                    let now = template_edit::layouts(process)?
                        .into_iter()
                        .find(|l| l.name == template);
                    let detail = json!({"template":template,"still_listed":now.is_some()});
                    let verdict = match &before {
                        Some(b) => template_edit::settle_delete(b, now.as_ref()),
                        None if now.is_none() => settle::Verdict::Reached,
                        None => settle::Verdict::Unknown,
                    };
                    Ok(if retry && verdict == settle::Verdict::Unchanged {
                        journal::Outcome::Diverged(detail)
                    } else {
                        verdict.outcome(detail)
                    })
                };
                let mut dispatch = || {
                    authority.authorize(token, &epoch)?;
                    if retry {
                        return Err(Error::new(
                            "action_uncertain",
                            "A retried request is never dispatched again",
                        ));
                    }
                    template_edit::delete(process, keys, template)
                };
                let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
                return Ok(json!({"receipt":receipt}));
            }
            let list = template_edit::layouts(process)?;
            let (want, before, _) = template_edit::build_want(&input, &list)?;
            let planned = if retry {
                None
            } else {
                let defs = template_edit::catalog(process)?;
                let usage = match existing {
                    Some(n) => Some(template_edit::usage(process, n)?),
                    None => None,
                };
                let planned = template_edit::plan_request(&input, &list, &defs, usage.as_ref())?;
                bounded_keys.preflight()?;
                Some(planned)
            };
            let action = json!({
                "kind": format!("template_{kind}"),
                "template": existing,
                "layout": {
                    "name": want.name,
                    "regiments": want.columns,
                    "support": want.support,
                    "priority": want.priority,
                },
            });
            let info = std::cell::RefCell::new(Value::Null);
            let popup_account = std::cell::RefCell::new(popup::Account::default());
            let keys = &bounded_keys;
            let mut settle = || {
                let now_list = template_edit::layouts(process)?;
                let now = now_list
                    .iter()
                    .find(|l| l.name == want.name)
                    .or_else(|| {
                        before
                            .as_ref()
                            .and_then(|b| now_list.iter().find(|l| l.name == b.name))
                    })
                    .cloned();
                let detail =
                    json!({"template":want.name,"layout_saved":now.as_ref() == Some(&want)});
                let verdict = template_edit::settle_layout(before.as_ref(), now.as_ref(), &want);
                Ok(if retry && verdict == settle::Verdict::Unchanged {
                    journal::Outcome::Diverged(detail)
                } else {
                    verdict.outcome(detail)
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let planned = planned.as_ref().ok_or_else(|| {
                    Error::new(
                        "action_uncertain",
                        "A retried request is never dispatched again",
                    )
                })?;
                // a popup arriving mid-edit: handled by its owner, the designer reopened and the
                // edit re-planned from the draft while the saved list shows nothing of it; done only
                // when the saved layout is read back (settle)
                let screen = popup::Game { process, keys };
                let (applied, popups) = popup::transaction(
                    &screen,
                    || template_edit::apply(process, keys, planned),
                    || {
                        template_edit::layouts(process).is_ok_and(|now_list| {
                            let now = now_list
                                .iter()
                                .find(|l| l.name == want.name)
                                .or_else(|| {
                                    before
                                        .as_ref()
                                        .and_then(|b| now_list.iter().find(|l| l.name == b.name))
                                })
                                .cloned();
                            template_edit::settle_layout(before.as_ref(), now.as_ref(), &want)
                                == settle::Verdict::Unchanged
                        })
                    },
                );
                *popup_account.borrow_mut() = popups;
                *info.borrow_mut() = applied?;
                Ok(())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            let row = template_edit::readback(process, &want.name).ok();
            let popups = popup::account_json(&popup_account.borrow());
            return Ok(
                json!({"receipt":receipt,"designer":*info.borrow(),"template":row,"popups":popups}),
            );
        }
        if name == "hoi4_special_project_recruit" {
            allowed(args, &["scientist", "request_id", "lease_token"])?;
            let scientist = special_projects::name_arg(args.get("scientist"), "scientist")?
                .ok_or_else(|| Error::new("invalid_arguments", "scientist is required"))?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(12)).min(lease_end),
                stop: None,
            };
            let check_input = || fence.input_check();
            let bounded_keys = self.keys.guarded(&fence, &check_input)?;
            let process: &dyn Process = &fence;
            let retry = actions.receipt_exists(id);
            if !retry {
                let before = special_projects::snapshot(process)?;
                // Political power is the top-bar text; unreadable means no pre-check on it.
                let power = country_status::status(process)
                    .ok()
                    .and_then(|v| v["fields"]["political_power"]["value"].as_f64());
                special_projects::plan_recruit(&before, scientist, power)?;
                bounded_keys.preflight()?;
            }
            let action = json!({"kind": "special_project_recruit", "scientist": scientist});
            let keys = &bounded_keys;
            let mut settle = || {
                let (owned, offered) = special_projects::recruit_view(process, scientist)?;
                let detail = json!({"scientist": scientist, "owned": owned, "offered": offered});
                let verdict = settle::special_recruit(owned, offered);
                Ok(if retry && verdict == settle::Verdict::Unchanged {
                    journal::Outcome::Diverged(detail)
                } else {
                    verdict.outcome(detail)
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if retry {
                    return Err(Error::new(
                        "action_uncertain",
                        "A retried request is never dispatched again",
                    ));
                }
                special_projects::recruit(process, keys, scientist)
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt}));
        }
        if name == "hoi4_research_start" {
            return self.order_research_start(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_production_priority" {
            allowed(
                args,
                &["line", "equipment", "to", "request_id", "lease_token"],
            )?;
            let key = string(args, "equipment")?;
            let to = args
                .get("to")
                .and_then(Value::as_str)
                .and_then(production::Move::parse)
                .ok_or_else(|| {
                    Error::new("invalid_arguments", "to must be top, up, down or bottom")
                })?;
            let index = args
                .get("line")
                .and_then(Value::as_u64)
                .filter(|v| *v < 2048)
                .ok_or_else(|| Error::new("invalid_arguments", "line must be 0..2047"))?
                as usize;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let all_lines = production::lines(process)?;
            let (handle, address) = all_lines
                .get(index)
                .filter(|l| l.key.as_deref() == Some(key))
                .map(|l| (l.handle, l.address))
                .ok_or_else(|| {
                    Error::new(
                        "invalid_target",
                        "No own line with this index and equipment",
                    )
                })?;
            // in process (family production2): the arrows' command, ChangePriority(line, place) with the absolute
            // place; the order is then read from the country's own line list (no view needs to be open)
            let mut prio_route = if actions.receipt_exists(id) {
                None
            } else {
                inproc::route("production2")
            };
            let own_order = || {
                production::lines(process)
                    .ok()
                    .map(|v| v.iter().map(|l| l.handle).collect::<Vec<u64>>())
            };
            let in_process = prio_route.is_some();
            let order = || {
                if in_process {
                    own_order().ok_or_else(|| Error::new("read_failed", "own lines"))
                } else {
                    ui::read(process, production::shown_order)
                }
            };
            let before = order().ok();
            let place =
                |o: &Option<Vec<u64>>| o.as_ref().and_then(|o| o.iter().position(|h| *h == handle));
            let retry = actions.receipt_exists(id);
            if !retry && !in_process {
                self.keys.preflight()?;
            }
            let action = json!({"kind":"production_priority","line":index,"equipment":key,
                "handle":format!("0x{handle:016x}"),"to":args["to"]});
            let mut settle = || {
                let now = order().ok();
                let (was, at) = (place(&before), place(&now));
                let count = now.as_ref().map_or(0, Vec::len);
                let wanted = was.map(|w| to.target(w, count));
                let detail = json!({"place_before":was,"place_after":at,"lines_shown":count});
                Ok(match (at, wanted) {
                    (Some(a), Some(w)) if a == w => journal::Outcome::Reached(detail),
                    (Some(a), _)
                        if retry
                            && (to == production::Move::Top && a == 0
                                || to == production::Move::Bottom && a + 1 == count) =>
                    {
                        journal::Outcome::Reached(detail)
                    }
                    (Some(a), Some(_)) if Some(a) != was => journal::Outcome::Diverged(detail),
                    _ if retry => journal::Outcome::Diverged(detail),
                    _ => journal::Outcome::Unchanged(detail),
                })
            };
            let keys = &self.keys;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if let (Some(ch), Some(now)) = (prio_route.as_mut(), own_order()) {
                    if let Some(at) = now.iter().position(|h| *h == handle) {
                        let want = to.target(at, now.len());
                        if want == at {
                            return Ok(());
                        }
                        match inproc::priority_post(ch, address, want, &mut || {
                            own_order().map(|o| o.iter().position(|h| *h == handle) == Some(want))
                        }) {
                            inproc::Routed::Done(_) => return Ok(()),
                            inproc::Routed::Refused(what) => {
                                return Err(inproc::refused_error(&what))
                            }
                            inproc::Routed::Gui => {}
                        }
                    }
                    keys.preflight()?;
                }
                production::prioritize(process, keys, handle, to)
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(
                json!({"receipt":receipt,"backend":if in_process { "inprocess" } else { "gui" }}),
            );
        }
        if name == "hoi4_production_add" || name == "hoi4_production_set" {
            return self.order_production(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_diplomacy_act"
            && args
                .get("action")
                .and_then(Value::as_str)
                .and_then(volunteers::Action::from_key)
                // an expeditionary force takes this path when it names its army; without one the
                // view's row answers as before (dialog_unsupported)
                .is_some_and(|a| a != volunteers::Action::Expedition || args.get("army").is_some())
        {
            // engineer 118/120: send_volunteers and recall_volunteers, the diplomacy view's own actions through the
            // module's diplomacy family (HOI4_BACKEND=inprocess until S25-VOLUNTEERS); one diplomacy tool:
            // these keys of hoi4_diplomacy_act carry `army` / `division_ids`; no mouse path (the dialog is not driven)
            allowed(
                args,
                &[
                    "action",
                    "country",
                    "army",
                    "division_ids",
                    "try_anyway",
                    "air",
                    "request_id",
                    "lease_token",
                ],
            )?;
            volunteers::allowed_mode(inproc::mode())?;
            // the send dialog's "Send Air Volunteers" box (the permission to rebase air wings to the
            // receiver's bases is asked with the land send)
            let air = match args.get("air") {
                None | Some(Value::Null) => false,
                Some(v) => v
                    .as_bool()
                    .ok_or_else(|| Error::new("invalid_arguments", "air must be true or false"))?,
            };
            let action = volunteers::Action::from_key(string(args, "action")?)
                .ok_or_else(|| Error::new("invalid_arguments", "not a volunteers action"))?;
            let country = string(args, "country")?;
            if !volunteers::valid_tag(country) {
                return Err(Error::new(
                    "invalid_arguments",
                    "country must be a country tag such as SPR",
                ));
            }
            let army = args.get("army").and_then(Value::as_str).map(str::to_string);
            let ids: Option<Vec<String>> = match args.get("division_ids") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_array()
                        .filter(|a| (1..=volunteers::MAX_DIVISIONS).contains(&a.len()))
                        .and_then(|a| {
                            a.iter()
                                .map(|x| {
                                    x.as_str()
                                        .filter(|s| !s.is_empty() && s.len() <= 64)
                                        .map(String::from)
                                })
                                .collect::<Option<Vec<String>>>()
                        })
                        .ok_or_else(|| {
                            Error::new("invalid_arguments", "division_ids: 1..64 division ids")
                        })?,
                ),
            };
            // s129e V5: volunteers abroad are no longer in the army they left; a recall names them by
            // division_ids alone (own divisions wherever they stand) or by the army they serve in now
            let recall_by_ids =
                action == volunteers::Action::Recall && army.is_none() && ids.is_some();
            if action.takes_divisions() && army.is_none() && !recall_by_ids {
                return Err(Error::new(
                    "invalid_arguments",
                    "send_volunteers and expeditionary_force name the army whose divisions go; recall_volunteers names the volunteers by division_ids (or the army they serve in)",
                ));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let observed = guard.observe(process)?;
            let epoch = observed.epoch;
            authority.authorize(token, &epoch)?;
            let mut route = inproc::route(action.family());
            if route.is_none() {
                return Err(Error::new(
                    "in_process_unavailable",
                    format!(
                        "the in-process module's {} family is not serving: nothing was posted",
                        action.family()
                    ),
                ));
            }
            let tag_index = ui::read(process, |r, i| diplomacy_state::tag_index_of(r, i, country))?;
            let divisions = match &army {
                None if recall_by_ids => {
                    let ids = ids.as_deref().unwrap_or_default();
                    ui::read(process, |r, i| armies::division_ptrs(r, i, ids)).map_err(|e| {
                        if e.code == "unknown_division" {
                            Error::new(
                                "unknown_division",
                                format!("{}: volunteers in transit are off the map (the game moves them for its transfer days) and are not our divisions to name until they arrive; read hoi4_armies after arrival", e.message),
                            )
                        } else {
                            e
                        }
                    })?
                }
                None => Vec::new(),
                Some(army) => {
                    if army.is_empty() || army.len() > 128 || army.chars().any(char::is_control) {
                        return Err(Error::new("invalid_arguments", "Invalid army name"));
                    }
                    let group = ui::read(process, |r, i| armies::group_address(r, i, army))?;
                    let in_group =
                        ui::read(process, |r, i| armies::group_division_ptrs(r, i, group))?;
                    match &ids {
                        Some(ids) => {
                            let ptrs = ui::read(process, |r, i| armies::division_ptrs(r, i, ids))?;
                            if let Some(k) = ptrs.iter().position(|p| !in_group.contains(p)) {
                                return Err(Error::new(
                                    "invalid_arguments",
                                    format!("division {} is not in {army}", ids[k]),
                                ));
                            }
                            ptrs
                        }
                        None => in_group,
                    }
                }
            };
            if action.takes_divisions()
                && (divisions.is_empty() || divisions.len() > volunteers::MAX_DIVISIONS)
            {
                return Err(Error::new(
                    "invalid_arguments",
                    format!(
                        "1..{} divisions per call (found {})",
                        volunteers::MAX_DIVISIONS,
                        divisions.len()
                    ),
                ));
            }
            let mut what = json!({"kind":"volunteers","action":action.op(),"country":country,"army":army,
                "divisions":divisions.len()});
            if air {
                what["air"] = json!(true);
            }
            // the ids of the divisions asked (the not-sent ones are named back), and the game's own rules
            let asked_ids: Vec<String> = ui::read(process, |r, _| {
                divisions
                    .iter()
                    .map(|d| armies::division_id_of(r, *d))
                    .collect::<Result<Vec<_>>>()
            })
            .unwrap_or_default();
            let rules = mgmt::game_dir(process)
                .map(|d| volunteers::rules(&volunteers::define_texts(&d)))
                .unwrap_or(Value::Null);
            let posted_n = std::cell::Cell::new(divisions.len());
            let mut reply = Value::Null;
            // live 126, S27 D3: a refusal by the game's check closes as refused, not unconfirmed
            let refused = std::cell::Cell::new(false);
            // s129e V3/V4: the game's check passes every action of one request against the same state,
            // so a request over the volunteer cap posts actions the game then drops. Divisions that go (volunteers, an
            // expedition) leave our army: the read-back counts how many left, and a partial transfer is the answer.
            let sent_from = match (&army, action) {
                (Some(army), volunteers::Action::Send | volunteers::Action::Expedition) => {
                    ui::read(process, |r, i| armies::group_address(r, i, army)).ok()
                }
                _ => None,
            };
            let mut settle = || -> Result<journal::Outcome> {
                if refused.get() {
                    // the game's own check refused it inside the module: nothing was posted, the refusal is the answer
                    return Ok(journal::Outcome::Unchanged(
                        json!({"refused_by_game_check": true}),
                    ));
                }
                let Some(group) = sent_from else {
                    // a recall: divisions abroad are not read yet
                    return Ok(journal::Outcome::Unobservable);
                };
                let Ok(still) = ui::read(process, |r, i| {
                    armies::group_division_ptrs_home(r, i, group)
                }) else {
                    return Ok(journal::Outcome::Unknown);
                };
                let gone = divisions.iter().filter(|d| !still.contains(d)).count();
                let posted = posted_n.get().min(divisions.len());
                let not_sent: Vec<String> = asked_ids.iter().skip(posted).cloned().collect();
                // the ids that left (the recall names them: volunteers abroad stand in no army of ours)
                let sent: Vec<String> = divisions
                    .iter()
                    .zip(asked_ids.iter())
                    .filter(|(d, _)| !still.contains(d))
                    .map(|(_, id)| id.clone())
                    .collect();
                // the reads walk the divisions that left (they stand in the receiver's list)
                armies::note_abroad(&sent);
                Ok(volunteers::with_sent(
                    volunteers::transfer_outcome(gone, posted, divisions.len(), &not_sent),
                    sent,
                ))
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let ch = route
                    .as_mut()
                    .ok_or_else(|| Error::new("in_process_unavailable", "no channel"))?;
                let mut res = volunteers::post(ch, action, tag_index, &divisions, air);
                // a first group the cap no longer fits whole: the game's check on one division decides
                if action == volunteers::Action::Send
                    && divisions.len() > 1
                    && matches!(&res, Err(e) if e.code == "refused_by_game")
                {
                    res = volunteers::post(ch, action, tag_index, &divisions[..1], air);
                    if res.is_ok() {
                        posted_n.set(1);
                    }
                }
                reply = res.map_err(|e| {
                    if e.code == "refused_by_game" {
                        refused.set(true);
                        Error::new("refused_by_game", volunteers::refusal(action, &rules))
                    } else {
                        e
                    }
                })?;
                if action == volunteers::Action::Send && posted_n.get() > 1 {
                    if let Some(n) = volunteers::divisions_posted(&reply) {
                        posted_n.set(n);
                    }
                }
                Ok(())
            };
            let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt,"in_process":reply,"rules":rules}));
        }
        if name == "hoi4_diplomacy" && args.get("catalog").and_then(Value::as_bool) == Some(true) {
            // the owner's rule: one dynamic diplomacy tool: every diplomatic action the game has, from the
            // module's catalog of the game's own action classes (and the content's scripted actions), each with the
            // game's own "can do" toward the country where the module can build it; no view is opened, nothing is sent
            allowed(args, &["catalog", "country", "lease_token"])?;
            let country = string(args, "country")?;
            if !volunteers::valid_tag(country) {
                return Err(Error::new(
                    "invalid_arguments",
                    "country must be a country tag such as POL",
                ));
            }
            let mut ch = match inproc::route("diplomacy") {
                Some(ch) => ch,
                None => {
                    return Err(Error::new(
                        "in_process_unavailable",
                        "the catalog is the in-process module's read: the module is not serving (HOI4_BACKEND=gui or the module is not loaded); hoi4_diplomacy without catalog reads the view's rows",
                    ))
                }
            };
            let cat = inproc_diplomacy::catalog(&mut ch)?;
            let tag_index = ui::read(process, |r, i| diplomacy_state::tag_index_of(r, i, country))?;
            let mut checks = Vec::new();
            for a in cat["actions"].as_array().into_iter().flatten() {
                let op = a["op"].as_str().unwrap_or("");
                // the check builds the action whole; division and war-goal shapes need their choices, so they are not asked
                if op.is_empty() || a["on"].as_bool() != Some(true) || a["shape"] != "simple" {
                    continue;
                }
                let fam = inproc_diplomacy::family_of(op);
                if !inproc::family_usable(&ch.hello, fam, inproc::Mode::InProcess) {
                    continue;
                }
                if let Ok(reply) = inproc_diplomacy::check(&mut ch, op, tag_index) {
                    checks.push((op.to_string(), reply));
                }
            }
            let scripted = process
                .identity()
                .map(|i| i.exe.clone())
                .and_then(|exe| crate::protocol::focus_content(&exe).ok())
                .map(|(content, _)| inproc_diplomacy::scripted_keys(&content))
                .unwrap_or_default();
            let mut out = inproc_diplomacy::listing(&cat, &checks, &scripted, |k| {
                diplomacy_keys::spec_of_key(k).is_some()
            });
            out["country"] = json!(country);
            out["note"] = json!("can_do is the game's own check (the one that enables the view's Send button), asked without sending; null = not asked (a shape that needs choices, or its family is not opted in). An action the game toggles (access, docking rights, embargo) revokes when already in force: read hoi4_diplomacy_state first. Send with hoi4_diplomacy_act and the row's key.");
            return Ok(out);
        }
        if name == "hoi4_diplomacy_act"
            && args
                .get("action")
                .and_then(Value::as_str)
                .is_some_and(|a| inproc_faction2::ACTIONS.contains(&a))
        {
            // the faction's intelligence slots and joint research through the module's faction2 family
            // (no mouse path; HOI4_BACKEND=inprocess until S36-FACTION2 passes)
            return inproc_faction2::act(args, process, guard, authority, actions);
        }
        if name == "hoi4_diplomacy_act"
            && matches!(
                args.get("action").and_then(Value::as_str),
                Some("faction_goal" | "become_spymaster")
            )
        {
            // the faction leader's own choices through the module's faction family (no mouse path;
            // HOI4_BACKEND=inprocess until S32-FACTION passes): a goal by its key or name from common/factions/goals into
            // a free slot of its category, or the spymaster role. The game's own check decides; a refusal posts nothing.
            allowed(
                args,
                &[
                    "action",
                    "faction_goal",
                    "list",
                    "request_id",
                    "lease_token",
                ],
            )?;
            let goal_action = string(args, "action")? == "faction_goal";
            let list = args.get("list").and_then(Value::as_bool) == Some(true);
            let goal = if goal_action {
                let all = inproc_faction::goals(process)?;
                if list {
                    // live 141 S32: each goal carries the game's own answer for setting it now, asked
                    // through the faction family without posting (check only); without the family it is null
                    let mut answers = vec![None; all.len()];
                    let asked = match inproc::route("faction") {
                        Some(mut ch) => {
                            for (i, g) in all.iter().enumerate() {
                                answers[i] = inproc_faction::goal_check(&mut ch, &g.key);
                            }
                            true
                        }
                        _ => false,
                    };
                    let available = answers.iter().filter(|a| **a == Some(true)).count();
                    return Ok(json!({
                        "faction_goals":inproc_faction::list_json(&all, &answers),
                        "available_count":asked.then_some(available),
                        "basis":if asked {
                            "available = the game's own check for setting the goal now (a faction we lead, the goal open to it, a free slot of its category, the initiative)"
                        } else {
                            "available is null: the module's faction family is not serving (HOI4_BACKEND=inprocess with faction opted in); the list is every goal of common/factions/goals"
                        }
                    }));
                }
                let asked = args
                    .get("faction_goal")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        Error::new(
                            "invalid_arguments",
                            "faction_goal: a goal's key or name (list:true lists them)",
                        )
                    })?;
                Some(inproc_faction::resolve(&all, asked)?.clone())
            } else {
                if list || args.get("faction_goal").is_some() {
                    return Err(Error::new(
                        "invalid_arguments",
                        "become_spymaster takes no faction_goal or list",
                    ));
                }
                None
            };
            let req = match &goal {
                Some(g) => inproc_faction::goal_request(&g.key)?,
                None => inproc_faction::spymaster_request()?,
            };
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let observed = guard.observe(process)?;
            let epoch = observed.epoch;
            authority.authorize(token, &epoch)?;
            let mut route = inproc::route("faction");
            if route.is_none() {
                return Err(Error::new(
                    "in_process_unavailable",
                    "faction goals and the spymaster role run only through the module's faction family (HOI4_BACKEND=inprocess with faction opted in, until S32-FACTION passes); nothing was sent",
                ));
            }
            let what = match &goal {
                Some(g) => {
                    json!({"kind":"diplomacy_act","action":"faction_goal","op":inproc_faction::GOAL_OP,
                    "faction_goal":g.key,"category":g.category})
                }
                None => {
                    json!({"kind":"diplomacy_act","action":"become_spymaster","op":inproc_faction::SPYMASTER_OP})
                }
            };
            let answer = match &goal {
                Some(_) => "this faction goal now (a faction led by us, the goal available to it, a free slot of its category, the initiative)",
                None => "the spymaster role now (a faction whose spymaster slot is empty, the initiative)",
            };
            let mut reply = Value::Null;
            // the module reads the faction's goal list back itself (executed = the goal is in the list); the spymaster
            // slot is not read yet: the posted count after the game's own check is the verdict
            // live 141 (S32): a refusal by the game's own check closes as that refusal, not action_unconfirmed
            let refused = std::cell::Cell::new(false);
            let mut settle = || -> Result<journal::Outcome> {
                Ok(if refused.get() {
                    journal::Outcome::Unchanged(json!({"refused_by_game_check": true}))
                } else {
                    journal::Outcome::Unobservable
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let ch = route
                    .as_mut()
                    .ok_or_else(|| Error::new("in_process_unavailable", "no channel"))?;
                match inproc_faction::post(ch, req.clone(), answer) {
                    inproc::Routed::Done(body) => {
                        reply = body;
                        Ok(())
                    }
                    inproc::Routed::Refused(what) => {
                        refused.set(true);
                        Err(inproc::refused_error(&what))
                    }
                    inproc::Routed::Gui => Err(Error::new(
                        "in_process_unavailable",
                        "the module did not post it (see its log); there is no mouse path, so nothing was sent",
                    )),
                }
            };
            let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
            let in_list = goal
                .is_some()
                .then(|| reply["module"]["executed"].as_i64().unwrap_or(0) > 0);
            return Ok(json!({"receipt":receipt,"in_process":reply,"goal_in_list":in_list}));
        }
        if name == "hoi4_diplomacy_act"
            && matches!(
                args.get("action").and_then(Value::as_str),
                Some("justify_war_goal" | "generate_war_goal")
            )
            && args.get("war_goal_key").is_some()
        {
            // justify by the war goal's own key (common/wargoals: take_state, annex_everything, ...) and the
            // states by id, through the module's diplomacy2 family (the catalog's generate_war_goal row; HOI4_BACKEND=
            // inprocess until S27-DIPLOMACY-ANY passes). Without war_goal_key the view's dialog is driven as before
            // (war_goal by display name, states by name).
            allowed(
                args,
                &[
                    "action",
                    "country",
                    "war_goal_key",
                    "state_ids",
                    "request_id",
                    "lease_token",
                ],
            )?;
            let country = string(args, "country")?;
            if !volunteers::valid_tag(country) {
                return Err(Error::new(
                    "invalid_arguments",
                    "country must be a country tag such as POL",
                ));
            }
            let goal = string(args, "war_goal_key")?.to_string();
            let states: Vec<i32> = match args.get("state_ids") {
                None | Some(Value::Null) => Vec::new(),
                Some(v) => v
                    .as_array()
                    .and_then(|a| {
                        a.iter()
                            .map(|x| x.as_i64().and_then(|n| i32::try_from(n).ok()))
                            .collect::<Option<Vec<i32>>>()
                    })
                    .ok_or_else(|| Error::new("invalid_arguments", "state_ids: state ids"))?,
            };
            inproc_diplomacy::justify_request(1, &goal, &states)?; // the arguments' own checks, before any read
                                                                   // live 141 (S27 D7): a key the game's files do not define is refused before any input, not sent
            if let Some(keys) = diplomacy_state::wargoal_keys(process) {
                if !keys.contains(&goal) {
                    let low = goal.to_lowercase();
                    let near: Vec<&String> = keys
                        .iter()
                        .filter(|k| k.contains(&low) || low.contains(k.as_str()))
                        .take(8)
                        .collect();
                    return Err(Error::new(
                        "invalid_arguments",
                        format!(
                            "war_goal_key {goal} is no war goal type of common/wargoals; close keys: {near:?}; nothing was sent"
                        ),
                    ));
                }
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let observed = guard.observe(process)?;
            let epoch = observed.epoch;
            authority.authorize(token, &epoch)?;
            let mut route = inproc::route("diplomacy2");
            if route.is_none() {
                return Err(Error::new(
                    "in_process_unavailable",
                    "justify_war_goal with war_goal_key runs through the module's diplomacy2 family (HOI4_BACKEND=inprocess with diplomacy2 opted in, until S27-DIPLOMACY-ANY passes); pass war_goal (display name) and states (names) for the view's dialog instead; nothing was sent",
                ));
            }
            let tag_index = ui::read(process, |r, i| diplomacy_state::tag_index_of(r, i, country))?;
            let what = json!({"kind":"diplomacy_act","action":"justify_war_goal","op":inproc_diplomacy::JUSTIFY_OP,
                "country":country,"war_goal_key":goal,"state_ids":states});
            let mut reply = Value::Null;
            // the justification in progress is not read yet: the module's posted count after the game's own check is the
            // verdict (S27 maps the read-back: the country's war goal list gains the target)
            // live 126, S27 D3: a refusal by the game's check closes as refused, not unconfirmed
            let refused = std::cell::Cell::new(false);
            let mut settle = || -> Result<journal::Outcome> {
                if refused.get() {
                    // the game's own check refused it inside the module: nothing was posted, the refusal is the answer
                    Ok(journal::Outcome::Unchanged(
                        json!({"refused_by_game_check": true}),
                    ))
                } else {
                    Ok(journal::Outcome::Unobservable)
                }
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let ch = route
                    .as_mut()
                    .ok_or_else(|| Error::new("in_process_unavailable", "no channel"))?;
                match inproc_diplomacy::justify(ch, tag_index, &goal, &states) {
                    inproc::Routed::Done(body) => {
                        reply = body;
                        Ok(())
                    }
                    inproc::Routed::Refused(what) => {
                        refused.set(true);
                        Err(inproc::refused_error(&what))
                    }
                    inproc::Routed::Gui => Err(Error::new(
                        "in_process_unavailable",
                        "the module did not post the justification (see its log): nothing was sent",
                    )),
                }
            };
            let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt,"in_process":reply}));
        }
        if name == "hoi4_diplomacy_act"
            && args.get("action").and_then(Value::as_str) == Some("start_lend_lease")
            && args.get("lend_lease").is_some()
        {
            // a lend-lease offer names our designs, each with its amount and pool (`lend_lease`: rows of
            // {equipment, amount, per}), as the lend-lease dialog fills its rows. It goes through the module's diplomacy
            // family (the hand row diplomacy.lend_lease; HOI4_BACKEND=inprocess until its live step passes); the game's
            // own check decides (stock, relations, war). Without `lend_lease` the view's row is driven as before.
            allowed(
                args,
                &[
                    "action",
                    "country",
                    "lend_lease",
                    "request_id",
                    "lease_token",
                ],
            )?;
            let country = string(args, "country")?.to_string();
            if !volunteers::valid_tag(&country) {
                return Err(Error::new(
                    "invalid_arguments",
                    "country must be a country tag such as ITA",
                ));
            }
            let rows: Vec<Value> = args
                .get("lend_lease")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if rows.is_empty() || rows.len() > inproc_diplomacy::LEND_LEASE_MAX {
                return Err(Error::new(
                    "invalid_arguments",
                    format!(
                        "lend_lease: 1..{} rows of {{equipment, amount, per}}",
                        inproc_diplomacy::LEND_LEASE_MAX
                    ),
                ));
            }
            let mut wanted = Vec::new();
            for row in &rows {
                let equipment = row.get("equipment").and_then(Value::as_str).unwrap_or("");
                let amount = row.get("amount").and_then(Value::as_f64).unwrap_or(0.0);
                let per = row.get("per").and_then(Value::as_str).unwrap_or("month");
                let kind = inproc_diplomacy::lend_lease_kind(per).ok_or_else(|| {
                    Error::new("invalid_arguments", "per is month, share or once")
                })?;
                if equipment.is_empty() {
                    return Err(Error::new(
                        "invalid_arguments",
                        "each lend_lease row names its equipment (a design name or an equipment type key)",
                    ));
                }
                wanted.push((equipment.to_string(), kind, amount));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let observed = guard.observe(process)?;
            let epoch = observed.epoch;
            authority.authorize(token, &epoch)?;
            let mut route = inproc::route("diplomacy");
            if route.is_none() {
                return Err(Error::new(
                    "in_process_unavailable",
                    "start_lend_lease with lend_lease runs through the module's diplomacy family (HOI4_BACKEND=inprocess with diplomacy opted in, until its live step passes); nothing was sent",
                ));
            }
            let tag_index = ui::read(process, |r, i| {
                diplomacy_state::tag_index_of(r, i, &country)
            })?;
            // our own designs, matched as the licence request matches the licensor's (a design's shown name, else the
            // newest design of that equipment type)
            let own: Vec<_> = designs::read_all(process)?
                .into_iter()
                .map(|d| d.variant)
                .collect();
            let mut items = Vec::new();
            for (equipment, kind, amount) in &wanted {
                let picked = designs::pick_for_licence(&own, std::slice::from_ref(equipment))?;
                items.push((picked.first().copied().unwrap_or(0), *kind, *amount));
            }
            let req = inproc_diplomacy::lend_lease_request(tag_index, &items)?;
            let what = json!({"kind":"diplomacy_act","action":"start_lend_lease","op":inproc_diplomacy::LEND_LEASE_OP,
                "country":country,"lend_lease":rows});
            let mut reply = Value::Null;
            let refused = std::cell::Cell::new(false);
            let mut settle = || -> Result<journal::Outcome> {
                if refused.get() {
                    Ok(journal::Outcome::Unchanged(
                        json!({"refused_by_game_check": true}),
                    ))
                } else {
                    Ok(journal::Outcome::Unobservable)
                }
            };
            let mut req = Some(req);
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let ch = route
                    .as_mut()
                    .ok_or_else(|| Error::new("in_process_unavailable", "no channel"))?;
                let r = req
                    .take()
                    .ok_or_else(|| Error::new("in_process_unavailable", "already sent"))?;
                match inproc_diplomacy::post_prepared(ch, r, "this lend-lease offer now") {
                    inproc::Routed::Done(body) => {
                        reply = body;
                        Ok(())
                    }
                    inproc::Routed::Refused(what) => {
                        refused.set(true);
                        Err(inproc::refused_error(&what))
                    }
                    inproc::Routed::Gui => Err(Error::new(
                        "in_process_unavailable",
                        "the module did not post the offer (see its log): nothing was sent",
                    )),
                }
            };
            let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt,"in_process":reply}));
        }
        if name == "hoi4_diplomacy_act"
            && ((matches!(
                args.get("action").and_then(Value::as_str),
                Some("request_licence_production" | "request_licensed_production")
            ) && args.get("equipment").is_some())
                || (args
                    .get("action")
                    .and_then(Value::as_str)
                    .and_then(inproc_diplomacy::tag_list_op)
                    .is_some()
                    && args.get("enemy").is_some()))
        {
            // a licence request names the licensor's designs (`equipment`: shown design names or equipment
            // type keys, as the licence dialog lists the licensor's designs); a call to arms / joining the ally's war
            // names the enemy (`enemy`: the tag whose war it is). Both go through the module's diplomacy2 family (the
            // catalog's variant_list and tag_list rows; HOI4_BACKEND=inprocess until S27 D9/D10 pass); the game's own
            // check decides. Without `equipment` / `enemy` the view's row is driven as before.
            allowed(
                args,
                &[
                    "action",
                    "country",
                    "equipment",
                    "enemy",
                    "request_id",
                    "lease_token",
                ],
            )?;
            let key = string(args, "action")?.to_string();
            let country = string(args, "country")?.to_string();
            if !volunteers::valid_tag(&country) {
                return Err(Error::new(
                    "invalid_arguments",
                    "country must be a country tag such as ITA",
                ));
            }
            let licence = inproc_diplomacy::tag_list_op(&key).is_none();
            let wanted: Vec<String> = if licence {
                let w: Vec<String> = args
                    .get("equipment")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                if w.is_empty() || w.len() > inproc_diplomacy::LICENCE_MAX {
                    return Err(Error::new(
                        "invalid_arguments",
                        format!(
                            "equipment: 1..{} of the licensor's design names or equipment type keys",
                            inproc_diplomacy::LICENCE_MAX
                        ),
                    ));
                }
                w
            } else {
                Vec::new()
            };
            let enemy = if licence {
                String::new()
            } else {
                let e = string(args, "enemy")?.to_string();
                if !volunteers::valid_tag(&e) || e == country {
                    return Err(Error::new(
                        "invalid_arguments",
                        "enemy must be the tag of the country whose war it is (not the ally)",
                    ));
                }
                e
            };
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let observed = guard.observe(process)?;
            let epoch = observed.epoch;
            authority.authorize(token, &epoch)?;
            let mut route = inproc::route("diplomacy2");
            if route.is_none() {
                return Err(Error::new(
                    "in_process_unavailable",
                    format!("{key} with {} runs through the module's diplomacy2 family (HOI4_BACKEND=inprocess with diplomacy2 opted in, until its live step passes); nothing was sent", if licence { "equipment" } else { "enemy" }),
                ));
            }
            let tag_index = ui::read(process, |r, i| {
                diplomacy_state::tag_index_of(r, i, &country)
            })?;
            let (req, what) = if licence {
                let all = designs::designs_of_country(process, tag_index)?;
                let picked = designs::pick_for_licence(&all, &wanted)?;
                (
                    inproc_diplomacy::licence_request(tag_index, &picked)?,
                    json!({"kind":"diplomacy_act","action":"request_licence_production","op":inproc_diplomacy::LICENCE_OP,
                        "country":country,"equipment":wanted}),
                )
            } else {
                let enemy_index =
                    ui::read(process, |r, i| diplomacy_state::tag_index_of(r, i, &enemy))?;
                let op = inproc_diplomacy::tag_list_op(&key).unwrap_or_default();
                (
                    inproc_diplomacy::tag_list_request(op, tag_index, enemy_index)?,
                    json!({"kind":"diplomacy_act","action":key,"op":op,"country":country,"enemy":enemy}),
                )
            };
            let mut reply = Value::Null;
            let refused = std::cell::Cell::new(false);
            let mut settle = || -> Result<journal::Outcome> {
                if refused.get() {
                    Ok(journal::Outcome::Unchanged(
                        json!({"refused_by_game_check": true}),
                    ))
                } else {
                    Ok(journal::Outcome::Unobservable)
                }
            };
            let mut req = Some(req);
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let ch = route
                    .as_mut()
                    .ok_or_else(|| Error::new("in_process_unavailable", "no channel"))?;
                let r = req
                    .take()
                    .ok_or_else(|| Error::new("in_process_unavailable", "already sent"))?;
                match inproc_diplomacy::post_prepared(ch, r, "this diplomatic action now") {
                    inproc::Routed::Done(body) => {
                        reply = body;
                        Ok(())
                    }
                    inproc::Routed::Refused(what) => {
                        refused.set(true);
                        Err(inproc::refused_error(&what))
                    }
                    inproc::Routed::Gui => Err(Error::new(
                        "in_process_unavailable",
                        "the module did not post the action (see its log): nothing was sent",
                    )),
                }
            };
            let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt,"in_process":reply}));
        }
        if name == "hoi4_diplomacy_act"
            && args.get("action").and_then(Value::as_str).is_some_and(|a| {
                !a.is_empty()
                    && a.len() <= 64
                    && a.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    && diplomacy_keys::spec_of_key(a).is_none()
                    && diplomacy_keys::spec_of_row(a).is_none()
                    && volunteers::Action::from_key(a).is_none()
            })
            && args.get("country").is_some()
        {
            // a catalog key with no view row the tool reads (a class the game has: air base access, naval
            // blockade, autonomy, peace proposal, licence access ...; or one a later game adds): the module's diplomacy2
            // family builds it by its shape; the game's own check decides. Off under `auto` until S27-DIPLOMACY-ANY.
            allowed(args, &["action", "country", "request_id", "lease_token"])?;
            let key = string(args, "action")?.to_string();
            let country = string(args, "country")?;
            if !volunteers::valid_tag(country) {
                return Err(Error::new(
                    "invalid_arguments",
                    "country must be a country tag such as POL",
                ));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let observed = guard.observe(process)?;
            let epoch = observed.epoch;
            authority.authorize(token, &epoch)?;
            let mut route = inproc::route("diplomacy2");
            let cat = match route.as_mut() {
                Some(ch) => inproc_diplomacy::catalog(ch)?,
                None => {
                    return Err(Error::new(
                        "in_process_unavailable",
                        format!("{key}: the module's diplomacy2 family is not serving (HOI4_BACKEND=inprocess with diplomacy2 opted in, until S27-DIPLOMACY-ANY passes); this action has no view row the tool reads, so nothing was sent"),
                    ))
                }
            };
            let e = inproc_diplomacy::entry(&cat, &key).ok_or_else(|| {
                Error::new(
                    "action_not_offered",
                    format!("{key} is not a diplomatic action of this game: hoi4_diplomacy with catalog:true lists them"),
                )
            })?;
            let op = e["op"].as_str().unwrap_or("").to_string();
            if op.is_empty() || e["on"].as_bool() != Some(true) || e["shape"] != "simple" {
                // the two shapes the module builds with their choices name the arguments they take
                let hint = match e["shape"].as_str() {
                    Some("war_goal_type") => {
                        " (pass action justify_war_goal with war_goal_key and state_ids)"
                    }
                    Some("division_list") => " (pass action expeditionary_force with army)",
                    Some("variant_list") => {
                        " (pass action request_licence_production with equipment: the licensor's design names)"
                    }
                    Some("tag_list") => " (pass action call_to_arms or join_allies with enemy: the tag whose war it is)",
                    _ => " (the module does not build it yet)",
                };
                return Err(Error::new(
                    "dialog_unsupported",
                    format!("{key}: shape {}{hint}; nothing was sent", e["shape"]),
                ));
            }
            let tag_index = ui::read(process, |r, i| diplomacy_state::tag_index_of(r, i, country))?;
            let what = json!({"kind":"diplomacy_act","action":key,"op":op,"country":country});
            let mut reply = Value::Null;
            // no relation read is mapped for these classes yet: the module's posted count after the game's own check is
            // the verdict (S27 maps the read-back per action)
            // live 126, S27 D3: a refusal by the game's check closes as refused, not unconfirmed
            let refused = std::cell::Cell::new(false);
            let mut settle = || -> Result<journal::Outcome> {
                if refused.get() {
                    // the game's own check refused it inside the module: nothing was posted, the refusal is the answer
                    Ok(journal::Outcome::Unchanged(
                        json!({"refused_by_game_check": true}),
                    ))
                } else {
                    Ok(journal::Outcome::Unobservable)
                }
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let ch = route
                    .as_mut()
                    .ok_or_else(|| Error::new("in_process_unavailable", "no channel"))?;
                match inproc_diplomacy::act(ch, &op, tag_index) {
                    inproc::Routed::Done(body) => {
                        reply = body;
                        Ok(())
                    }
                    inproc::Routed::Refused(what) => {
                        refused.set(true);
                        Err(inproc::refused_error(&what))
                    }
                    inproc::Routed::Gui => Err(Error::new(
                        "in_process_unavailable",
                        "the module did not post the action (see its log); this action has no view row, so the mouse sent nothing",
                    )),
                }
            };
            let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt,"in_process":reply}));
        }
        if name == "hoi4_diplomacy" || name == "hoi4_diplomacy_act" {
            let act = name == "hoi4_diplomacy_act";
            if act {
                allowed(
                    args,
                    &[
                        "state_id",
                        "country",
                        "action",
                        "war_goal",
                        "states",
                        "try_anyway",
                        "accept_widening",
                        "confirm",
                        "request_id",
                        "lease_token",
                    ],
                )?;
            } else {
                allowed(
                    args,
                    &[
                        "state_id",
                        "country",
                        "countries",
                        "action",
                        "war_goal",
                        "states",
                        "lease_token",
                    ],
                )?;
            }
            let text_ok =
                |v: &str| !v.is_empty() && v.len() <= 128 && !v.chars().any(char::is_control);
            let tag_ok = |v: &str| {
                v.len() == 3
                    && v.bytes()
                        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            };
            let tag_of = |v: &Value| -> Result<String> {
                v.as_str()
                    .filter(|t| tag_ok(t))
                    .map(str::to_string)
                    .ok_or_else(|| {
                        Error::new(
                            "invalid_arguments",
                            "country must be a three-letter tag such as POL",
                        )
                    })
            };
            let state_arg =
                match args.get("state_id") {
                    None => None,
                    Some(v) => Some(v.as_i64().filter(|v| (1..4096).contains(v)).ok_or_else(
                        || Error::new("invalid_arguments", "state_id must be 1..4095"),
                    )? as i32),
                };
            let country_arg = args.get("country").map(tag_of).transpose()?;
            let many: Vec<String> = match args.get("countries") {
                None => Vec::new(),
                Some(v) => v
                    .as_array()
                    .filter(|a| a.len() <= 6 && !a.is_empty())
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "countries must list 1..6 tags")
                    })?
                    .iter()
                    .map(&tag_of)
                    .collect::<Result<Vec<_>>>()?,
            };
            if state_arg.is_some() && country_arg.is_some() {
                return Err(Error::new(
                    "invalid_arguments",
                    "Give country or state_id, not both",
                ));
            }
            let token = string(args, "lease_token")?;
            let kind = match args.get("war_goal") {
                None => None,
                Some(v) => Some(
                    v.as_str()
                        .filter(|v| text_ok(v))
                        .ok_or_else(|| Error::new("invalid_arguments", "Invalid war_goal"))?,
                ),
            };
            let states = match args.get("states") {
                None => Vec::new(),
                Some(v) => v
                    .as_array()
                    .filter(|a| a.len() <= 5)
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "states must list up to 5 names")
                    })?
                    .iter()
                    .map(|s| {
                        s.as_str()
                            .filter(|s| text_ok(s))
                            .map(str::to_string)
                            .ok_or_else(|| Error::new("invalid_arguments", "Invalid state name"))
                    })
                    .collect::<Result<Vec<_>>>()?,
            };
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let target = match (state_arg, country_arg) {
                (Some(state), None) => Some(diplomacy::Target::State(state)),
                (None, Some(tag)) => Some(diplomacy::Target::Country(tag)),
                _ => None,
            };
            if !act {
                self.keys.preflight()?;
                if !many.is_empty() {
                    if target.is_some() || args.contains_key("action") {
                        return Err(Error::new(
                            "invalid_arguments",
                            "countries cannot be combined with country, state_id or action",
                        ));
                    }
                    let mut out = Vec::new();
                    for tag in many {
                        out.push(
                            match diplomacy::actions(process, &self.keys, &diplomacy::Target::Country(tag.clone())) {
                                Ok(v) => v,
                                Err(e) => json!({"country":tag,"error":{"code":e.code,"message":e.message}}),
                            },
                        );
                    }
                    return Ok(json!({"countries":out}));
                }
                let target = target.ok_or_else(|| {
                    Error::new("invalid_arguments", "country (tag) or state_id is required")
                })?;
                return match args.get("action") {
                    None => diplomacy::actions(process, &self.keys, &target),
                    Some(a) => {
                        let a = a.as_str().filter(|v| text_ok(v)).ok_or_else(|| {
                            Error::new("invalid_arguments", "Invalid action name")
                        })?;
                        diplomacy::preview(process, &self.keys, &target, a, kind, &states)
                    }
                };
            }
            let target = target.ok_or_else(|| {
                Error::new("invalid_arguments", "country (tag) or state_id is required")
            })?;
            let action_name = string(args, "action")?;
            if !text_ok(action_name) {
                return Err(Error::new("invalid_arguments", "Invalid action name"));
            }
            let flag = |key: &str| -> Result<bool> {
                match args.get(key) {
                    None => Ok(false),
                    Some(v) => v.as_bool().ok_or_else(|| {
                        Error::new("invalid_arguments", format!("{key} must be boolean"))
                    }),
                }
            };
            let try_anyway = flag("try_anyway")?;
            let confirm = match args.get("confirm") {
                None => None,
                Some(v) => Some(
                    v.as_str()
                        .filter(|v| text_ok(v))
                        .ok_or_else(|| Error::new("invalid_arguments", "Invalid confirm"))?,
                ),
            };
            let id = string(args, "request_id")?;
            let (state_json, country_json) = match &target {
                diplomacy::Target::State(s) => (json!(s), Value::Null),
                diplomacy::Target::Country(t) => (Value::Null, json!(t)),
            };
            let action = json!({"kind":"diplomacy_act","state_id":state_json,"country":country_json,"action":action_name,"war_goal":kind,"states":states,"try_anyway":try_anyway});
            let retry = actions.receipt_exists(id);
            let keys = &self.keys;
            // an action the module sends as the view does (no view opened), for a country target; the
            // relation snapshot before it is the same read-back the mouse path uses. Off under `auto` until passed live.
            // s129e: send_attache ETH named by a state went to the mouse: a state target is its owner's
            // tag, the same country the view's map click names, so it goes in process too
            let inproc_op = match &target {
                _ if !retry => diplomacy_keys::spec_of_key(action_name)
                    .or_else(|| diplomacy_keys::spec_of_row(action_name))
                    .and_then(|s| inproc_diplomacy::op_of(s.key)),
                _ => None,
            };
            let diplo_route = std::cell::RefCell::new(
                inproc_op.and_then(|op| inproc::route(inproc_diplomacy::family_of(op))),
            );
            let war_checks = |key: Option<&str>, tag: &str| -> Result<()> {
                if key == Some("declare_war") && confirm != Some("declare_war") {
                    return Err(Error::new(
                        "confirmation_required",
                        "Declaring war is one explicit step: repeat the call with confirm:\"declare_war\" (the game accepts it only with a completed war goal)",
                    ));
                }
                if key == Some("declare_war") && !flag("accept_widening")? {
                    // Ger1 declared on Poland without reading its guarantors: Britain
                    // and France joined and walked through an empty Rhine. Refuse before input when
                    // a country that would join borders us without a held front.
                    self.check_war_widening(process, tag)?;
                }
                Ok(())
            };
            let mut inproc_before = None;
            let plan = if retry {
                None
            } else if diplo_route.borrow().is_some() {
                let tag = diplomacy::target_tag(process, &target)?;
                war_checks(
                    diplomacy_keys::spec_of_key(action_name)
                        .or_else(|| diplomacy_keys::spec_of_row(action_name))
                        .map(|s| s.key),
                    &tag,
                )?;
                inproc_before = Some(ui::read(process, |r, i| {
                    diplomacy_state::snapshot(r, i, &tag)
                })?);
                None
            } else {
                keys.preflight()?;
                let plan = diplomacy::plan(process, keys, &target, action_name, try_anyway)?;
                war_checks(plan.spec.map(|s| s.key), &plan.tag)?;
                Some(plan)
            };
            let inproc_ai_sent = std::cell::Cell::new(false);
            let tag = match &plan {
                Some(p) => p.tag.clone(),
                None => diplomacy::target_tag(process, &target)?,
            };
            let spec = match &plan {
                Some(p) => p.spec,
                None => diplomacy_keys::spec_of_key(action_name)
                    .or_else(|| diplomacy_keys::spec_of_row(action_name)),
            };
            let sent = std::cell::Cell::new(false);
            let proven = std::cell::Cell::new(false);
            let dialog = std::cell::RefCell::new(Value::Null);
            let mut settle = || {
                let snap = ui::read(process, |r, i| diplomacy_state::snapshot(r, i, &tag))?;
                let mut verdict = diplomacy_keys::verdict(
                    spec,
                    plan.as_ref().map(|p| &p.before).or(inproc_before.as_ref()),
                    &snap,
                    proven.get(),
                );
                if verdict == settle::Verdict::Unknown && !retry && !sent.get() {
                    verdict = settle::Verdict::Unchanged;
                }
                // An AI-decided proposal is answered when the game runs: while it
                // is paused a proposal the AI accepts leaves no relation yet. It
                // is recorded as sent and never retried (Diverged), not as unchanged.
                let reply = dialog
                    .borrow()
                    .get("diplo_reply")
                    .and_then(Value::as_str)
                    .map(str::to_lowercase)
                    .unwrap_or_default();
                // a proposal sent in process has no dialog text; the game's own check passed and the
                // command was posted, so the target's AI answers when the game runs (the same as a sent dialog)
                let awaiting = verdict == settle::Verdict::Unchanged
                    && spec.is_some_and(|s| s.ai_decides)
                    && sent.get()
                    && ((reply.contains("will accept") && !reply.contains("not accept"))
                        || inproc_ai_sent.get());
                if awaiting {
                    verdict = settle::Verdict::Diverged;
                }
                let detail = json!({"country":tag,"outcome":if awaiting {"sent_awaiting_ai_reply: the country accepts when the game runs; check hoi4_diplomacy_state"} else {""},"ai_reply":reply,
                    "relations":snap.rels.iter().map(|(k, f)| json!({"kind":k,"from_player":f})).collect::<Vec<_>>(),
                    "own_war_goals_against":snap.goals,"at_war":snap.at_war,"in_player_faction":snap.same_faction,
                    "proof":proven.get(),"dialog":dialog.borrow().clone()});
                Ok(verdict.outcome(detail))
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if let (Some(op), Some(ch)) = (inproc_op, diplo_route.borrow_mut().as_mut()) {
                    let idx = ui::read(process, |r, i| diplomacy_state::tag_index_of(r, i, &tag))?;
                    // s129e V7: the attache after volunteers passed the check and the AI dropped it: an
                    // AI-decided request is asked for the acceptance the view shows first; at or below 0 the AI refuses,
                    // named with its parts, and nothing is sent (try_anyway sends it anyway)
                    if spec.is_some_and(|s| s.ai_decides) {
                        if let Some((total, parts)) = inproc_diplomacy::acceptance(ch, op, idx)
                            .ok()
                            .as_ref()
                            .and_then(inproc_diplomacy::acceptance_of)
                        {
                            *dialog.borrow_mut() =
                                json!({"acceptance":total,"acceptance_parts":parts});
                            if let (false, Some(why)) =
                                (try_anyway, inproc_diplomacy::would_refuse(total, &parts))
                            {
                                // an attaché refused for the receiver's opinion says so, with the
                                // threshold from the game's defines (the executor improves relations first)
                                let gate = (spec.map(|s| s.key) == Some("send_attache"))
                                    .then(|| {
                                        let texts = mgmt::game_dir(process)
                                            .map(|d| volunteers::define_texts(&d))
                                            .unwrap_or_default();
                                        inproc_diplomacy::attache_opinion_gate(&texts, &parts)
                                    })
                                    .flatten();
                                let why = match gate {
                                    Some(g) => format!("{why}; {g}"),
                                    None => why,
                                };
                                return Err(Error::new("ai_would_refuse", why));
                            }
                        }
                    }
                    match inproc_diplomacy::act(ch, op, idx) {
                        inproc::Routed::Done(body) => {
                            sent.set(true);
                            // read-back: the relation the action makes, within 3 s
                            let deadline =
                                std::time::Instant::now() + std::time::Duration::from_secs(3);
                            loop {
                                let snap = ui::read(process, |r, i| {
                                    diplomacy_state::snapshot(r, i, &tag)
                                })?;
                                let reached = diplomacy_keys::verdict(
                                    spec,
                                    inproc_before.as_ref(),
                                    &snap,
                                    false,
                                ) == settle::Verdict::Reached;
                                // c9 round 30: a political-power fall is no proof (any concurrent spend falls
                                // too and the action's own cost is not read); only the relation the action makes
                                if reached || std::time::Instant::now() >= deadline {
                                    proven.set(reached);
                                    break;
                                }
                                crate::phase::sleep(std::time::Duration::from_millis(80));
                            }
                            inproc_ai_sent.set(spec.is_some_and(|s| s.ai_decides));
                            let acc = dialog.borrow().clone();
                            let mut body = body;
                            if acc.get("acceptance").is_some() {
                                body["acceptance"] = acc["acceptance"].clone();
                                body["acceptance_parts"] = acc["acceptance_parts"].clone();
                            }
                            *dialog.borrow_mut() = body;
                            return Ok(());
                        }
                        inproc::Routed::Refused(what) => return Err(inproc::refused_error(&what)),
                        inproc::Routed::Gui => {}
                    }
                }
                let fallback;
                let plan = match plan.as_ref() {
                    Some(p) => p,
                    // the module handed the action to the mouse (not an unexplained refusal): the view's own path
                    None if inproc_op.is_some() && !retry => {
                        keys.preflight()?;
                        fallback =
                            diplomacy::plan(process, keys, &target, action_name, try_anyway)?;
                        &fallback
                    }
                    None => return Err(Error::new("invalid_state", "No plan for this dispatch")),
                };
                let proof = diplomacy::execute(process, keys, plan, kind, &states, &sent)?;
                proven.set(diplomacy::proven(&proof));
                *dialog.borrow_mut() = proof.dialog;
                Ok(())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            // an action the module sent says so at the top, as every module route's reply does: the
            // executor's meter counted these as mouse orders (they hold no input) and ended its rounds
            let body = dialog.borrow().clone();
            let mut out = json!({"receipt":receipt});
            if body["backend"] == json!("inprocess") {
                out["in_process"] = body;
            }
            return Ok(out);
        }
        if name == "hoi4_construction_order" {
            allowed(args, &["line", "action", "request_id", "lease_token"])?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            // in process (family `construction`): the view's own move / the line's removal, no panel
            let order_retry = args
                .get("request_id")
                .and_then(Value::as_str)
                .is_some_and(|id| actions.receipt_exists(id));
            let mut order_route = if order_retry {
                None
            } else {
                inproc::route("construction")
            };
            let order_queue = match order_route {
                Some(_) => ui::read(process, crate::construction::inproc_queue).ok(),
                None => None,
            };
            if order_queue.is_none() {
                order_route = None;
            }
            if order_route.is_none() {
                self.keys.preflight()?;
            }
            let line = args
                .get("line")
                .and_then(Value::as_u64)
                .filter(|v| *v < 128)
                .ok_or_else(|| Error::new("invalid_arguments", "line must be 0..127"))?;
            let order = string(args, "action")?;
            let id = string(args, "request_id")?;
            // A journaled receipt like every other action: the executor settles an order by its
            // receipt, and an order without one was taken as uncertain and sent again
            // (shakedown sk2).
            let action = json!({"kind":"construction_order","line":line,"action":order});
            let done: std::cell::RefCell<Option<Value>> = std::cell::RefCell::new(None);
            let refused = std::cell::Cell::new(false);
            let mut settle = || {
                Ok(match (done.borrow().clone(), refused.get()) {
                    (Some(body), _) => journal::Outcome::Reached(body),
                    (None, true) => {
                        journal::Outcome::Unchanged(json!({"note": "refused before any click"}))
                    }
                    // Only this dispatch's own result says what happened to the order.
                    (None, false) => journal::Outcome::Unobservable,
                })
            };
            let keys = &self.keys;
            let mut order_reply = None;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if let Some(queue) = order_queue.as_ref() {
                    match construction_order_in_process(
                        process,
                        &mut order_route,
                        queue,
                        line as usize,
                        order,
                    ) {
                        Ok(Some((body, reply))) => {
                            order_reply = Some(reply);
                            *done.borrow_mut() = Some(body);
                            return Ok(());
                        }
                        Ok(None) => keys.preflight()?,
                        Err(e) => {
                            refused.set(matches!(e.code, "invalid_arguments" | "invalid_target"));
                            return Err(e);
                        }
                    }
                }
                match construction::reorder(process, keys, line as usize, order) {
                    Ok(body) => {
                        *done.borrow_mut() = Some(body);
                        Ok(())
                    }
                    Err(e) => {
                        // These are raised before the row button is clicked.
                        refused.set(matches!(
                            e.code,
                            "invalid_arguments" | "invalid_target" | "gui_target_unavailable"
                        ));
                        Err(e)
                    }
                }
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(with_inproc(receipt, order_reply));
        }
        if name == "hoi4_railway_build" {
            allowed(
                args,
                &[
                    "from_province",
                    "from_state",
                    "to_province",
                    "to_state",
                    "from_nearest_node",
                    "leg",
                    "to_nearest_node",
                    "level",
                    "request_id",
                    "lease_token",
                ],
            )?;
            let token = string(args, "lease_token")?;
            let id = string(args, "request_id")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let int = |k: &str| {
                args.get(k)
                    .and_then(Value::as_i64)
                    .and_then(|v| i32::try_from(v).ok())
                    .filter(|v| *v > 0)
            };
            let flag = |k: &str| args.get(k).and_then(Value::as_bool).unwrap_or(false);
            let (nearest, to_node) = (flag("from_nearest_node"), flag("to_nearest_node"));
            let leg = flag("leg");
            let level = match args.get("level") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|n| (1..=100).contains(n))
                        .ok_or_else(|| {
                            Error::new(
                                "invalid_arguments",
                                "level: the railway level to build to (1 or more)",
                            )
                        })?,
                ),
            };
            // The action is the request as asked (a retry of the same id matches it without new
            // reads); the resolved ends go into the receipt detail.
            let mut action = json!({"kind":"railway_build",
                "from_province":int("from_province"),"from_state":int("from_state"),
                "to_province":int("to_province"),"to_state":int("to_state"),
                "from_nearest_node":nearest,"to_nearest_node":to_node,"leg":leg});
            if let Some(l) = level {
                action["level"] = json!(l);
            }
            // A retry of a journaled id only settles; it never resolves or clicks again (a
            // railway order without a receipt was re-sent until its path stood at the highest
            // level and every later order "queued nothing", shakedown sk2).
            // with the module's railway family the path is drawn here and posted as
            // the construction view's own command (the mouse's Shift+Click route failed as
            // railway_not_queued in the Poland and France legs); the plan is checked before the
            // journal, so railway_complete / railway_queued / no_way are refusals before input.
            let mut channel = None;
            let mut plan = None;
            let route = if actions.receipt_exists(id) {
                None
            } else {
                let route = railway::resolve(
                    process,
                    (int("from_province"), int("from_state")),
                    (int("to_province"), int("to_state")),
                    nearest,
                    to_node,
                    leg,
                )?;
                match inproc::route("railway") {
                    Some(ch) => {
                        plan = Some(railway::command_plan(process, &route, level)?);
                        channel = Some(ch);
                    }
                    None if level.is_some() => {
                        return Err(Error::new(
                            "invalid_arguments",
                            "level needs the railway by command (the module's railway family): the \
                             mouse's railway tool builds one level above the path's highest. Nothing \
                             was sent",
                        ));
                    }
                    None => self.keys.preflight()?,
                }
                Some(route)
            };
            let before = match &route {
                Some(_) => railway::queue_work_now(process)?,
                None => i64::MAX,
            };
            let done: std::cell::RefCell<Option<Value>> = std::cell::RefCell::new(None);
            let refused = std::cell::Cell::new(false);
            let mut settle = |baseline: &Value| {
                if let Some(body) = done.borrow().clone() {
                    return Ok(journal::Outcome::Reached(body));
                }
                let base = baseline["queue_work"].as_i64().unwrap_or(i64::MAX);
                let now = railway::queue_work_now(process)?;
                let body = json!({"queue_work_before": base, "queue_work_after": now,
                    "route": route.as_ref().map(railway::Route::json),
                    "plan": plan.as_ref().map(railway::CommandPlan::json)});
                Ok(if now > base {
                    journal::Outcome::Reached(body)
                } else if refused.get() {
                    journal::Outcome::Unchanged(body)
                } else {
                    journal::Outcome::Unknown
                })
            };
            let keys = &self.keys;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let Some(route) = &route else {
                    return Err(Error::new(
                        "action_uncertain",
                        "A journaled railway order is only settled, never sent again",
                    ));
                };
                if let (Some(ch), Some(plan)) = (channel.as_mut(), plan.as_ref()) {
                    match railway::post_in_process(process, ch, route, plan)? {
                        railway::InprocRailway::Queued(body) => {
                            *done.borrow_mut() = Some(body);
                            return Ok(());
                        }
                        railway::InprocRailway::Refused(e) => {
                            refused.set(true);
                            return Err(e);
                        }
                        railway::InprocRailway::NotSeen(body) => {
                            // the game's check took it and it was posted, so a line that shows
                            // late still settles as Verified (the queue work grew)
                            refused.set(true);
                            return Err(Error::new(
                                "railway_not_queued",
                                format!(
                                    "The railway command passed the game's own check and was posted, \
                                     but no new railway line along the path showed in the own queue \
                                     within the settle time ({}; waited {} ms; link levels after the \
                                     post {}): {}",
                                    body["plan"],
                                    body["waited_ms"],
                                    body["link_levels_after"],
                                    body["verdict"].as_str().unwrap_or("")
                                ),
                            ));
                        }
                        railway::InprocRailway::Gui(why) if level.is_some() => {
                            refused.set(true);
                            return Err(Error::new(
                                "in_process_unavailable",
                                format!(
                                    "The module did not post the railway ({why}) and the mouse's \
                                     railway tool cannot build to a chosen level. Nothing was sent"
                                ),
                            ));
                        }
                        // the module did not post it: the mouse's railway tool takes the order
                        railway::InprocRailway::Gui(_) => keys.preflight()?,
                    }
                }
                let clicked = std::cell::Cell::new(false);
                match railway::dispatch(process, keys, route, before, &clicked) {
                    Ok(body) => {
                        *done.borrow_mut() = Some(body);
                        Ok(())
                    }
                    Err(e) => {
                        // Settled as not applied: a failure before the first map click, or
                        // railway_not_queued (the queue was read for 5 s after the clicks and
                        // never grew: the game refused the path). A failure between the clicks
                        // and the readback may have left a railway behind and stays uncertain.
                        refused.set(!clicked.get() || e.code == "railway_not_queued");
                        Err(e)
                    }
                }
            };
            let receipt = actions.execute_baselined(
                id,
                &epoch,
                action,
                json!({"queue_work": before}),
                &mut settle,
                &mut dispatch,
            )?;
            return Ok(json!({"receipt":receipt}));
        }
        if name == "hoi4_save" {
            allowed(args, &["request_id", "lease_token"])?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            self.keys.preflight()?;
            // a torn read is retried: one torn read used to count as "not running", and the save then left a
            // running game paused (a ladder bed stood paused 50 minutes after a save that answered success)
            let running_before = clock_now(process).map(|(paused, _)| !paused);
            let saved = ui::save_game(process, &self.keys, &save_folder(&self.directory))?;
            // The game's menu pauses it and the save leaves it paused (live, s1b: a
            // running game read paused after every save); a game that was running runs again.
            let resume = (running_before == Some(true)).then(|| {
                restore_running(&mut LiveResume {
                    process,
                    keys: &self.keys,
                })
            });
            return save_answer(saved, running_before, resume);
        }
        if name == "hoi4_trade" {
            allowed(args, &["resource", "limit", "lease_token"])?;
            let resource = match args.get("resource") {
                None => None,
                Some(v) => Some(
                    v.as_str()
                        .filter(|v| {
                            !v.is_empty() && v.len() <= 24 && !v.chars().any(char::is_control)
                        })
                        .ok_or_else(|| Error::new("invalid_arguments", "Invalid resource"))?,
                ),
            };
            let limit = match args.get("limit") {
                None => 30,
                Some(v) => v
                    .as_u64()
                    .filter(|v| (1..=60).contains(v))
                    .ok_or_else(|| Error::new("invalid_arguments", "limit must be 1..60"))?
                    as usize,
            };
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            self.keys.preflight()?;
            return trade::view(process, &self.keys, resource, limit);
        }
        if name == "hoi4_auto_import" {
            allowed(args, &["enabled", "budget", "request_id", "lease_token"])?;
            let enabled = match args.get("enabled") {
                None => None,
                Some(Value::Bool(v)) => Some(*v),
                Some(_) => return Err(Error::new("invalid_arguments", "enabled must be boolean")),
            };
            let budget = match args.get("budget") {
                None => None,
                Some(v) => Some(
                    v.as_i64()
                        .filter(|v| (0..=500).contains(v))
                        .ok_or_else(|| Error::new("invalid_arguments", "budget must be 0..500"))?,
                ),
            };
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            if enabled.is_none() && budget.is_none() {
                self.keys.preflight()?;
                let state = trade::auto_import_read(process, &self.keys)?;
                return Ok(json!({"auto_import":state.json(),"changed":false}));
            }
            let id = string(args, "request_id")?;
            let retry = actions.receipt_exists(id);
            if !retry {
                self.keys.preflight()?;
            }
            let keys = &self.keys;
            let action = json!({"kind":"auto_import","enabled":enabled,"budget":budget});
            let before = if retry {
                None
            } else {
                Some(trade::auto_import_read(process, keys)?)
            };
            let mut settle = || {
                let state = trade::auto_import_read(process, keys)?;
                let reached = enabled.is_none_or(|e| state.enabled == Some(e))
                    && budget.is_none_or(|b| state.budget == Some(b));
                let detail = state.json();
                Ok(if reached {
                    journal::Outcome::Reached(detail)
                } else if before.as_ref() == Some(&state) {
                    journal::Outcome::Unchanged(detail)
                } else {
                    journal::Outcome::Diverged(detail)
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                trade::auto_import_set(process, keys, enabled, budget).map(|_| ())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt}));
        }
        if name == "hoi4_trade_set" {
            allowed(
                args,
                &["resource", "country", "amount", "request_id", "lease_token"],
            )?;
            let resource = string(args, "resource")?;
            let country = string(args, "country")?;
            for (k, v, max) in [("resource", resource, 24), ("country", country, 64)] {
                if v.trim().is_empty() || v.len() > max || v.chars().any(char::is_control) {
                    return Err(Error::new("invalid_arguments", format!("Invalid {k}")));
                }
            }
            let amount = match args.get("amount") {
                Some(Value::String(s)) if s == "max" => trade::Amount::Max,
                Some(Value::String(s)) if s == "needed" => trade::Amount::Needed,
                Some(v) => trade::Amount::Exact(
                    v.as_i64()
                        .filter(|v| (0..=100_000).contains(v))
                        .ok_or_else(|| {
                            Error::new(
                                "invalid_arguments",
                                "amount must be 0..100000, \"max\" or \"needed\"",
                            )
                        })?,
                ),
                None => return Err(Error::new("invalid_arguments", "amount is required")),
            };
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let retry = actions.receipt_exists(id);
            let keys = &self.keys;
            let action = json!({"kind":"trade_set","resource":resource.to_lowercase(),"country":country.trim().to_lowercase(),"amount":format!("{amount:?}")});
            let plan = if retry {
                None
            } else {
                keys.preflight()?;
                Some(trade::plan(process, keys, resource, country)?)
            };
            let sent = std::cell::Cell::new(false);
            let chosen = std::cell::Cell::new(None::<i64>);
            let target_country = plan.as_ref().map(|p| p.country.clone());
            let before = plan
                .as_ref()
                .and_then(|p| trade::contracted(&p.partner.bought));
            let want_resource = plan.as_ref().map(|p| p.resource);
            let mut settle = || {
                let Some(name) = target_country.clone().or_else(|| Some(country.to_string()))
                else {
                    return Ok(journal::Outcome::Unknown);
                };
                let index = want_resource.or_else(|| {
                    (0..7).find(|i| trade::resource_name(*i) == resource.to_lowercase())
                });
                let now = trade::bought_now(process, &name)?;
                let expect = match &amount {
                    trade::Amount::Exact(n) => Some(*n),
                    _ => chosen.get(),
                };
                let detail = json!({"country":name,"resource":index.map(trade::resource_name),"units_bought_now":now,"expected":expect});
                Ok(match (now, expect) {
                    (Some(n), Some(e)) if n == e && (before != Some(n) || sent.get()) => {
                        journal::Outcome::Reached(detail)
                    }
                    (Some(n), _) if Some(n) == before && !sent.get() => {
                        journal::Outcome::Unchanged(detail)
                    }
                    (Some(n), Some(_)) if Some(n) == before => journal::Outcome::Unchanged(detail),
                    (Some(_), _) => journal::Outcome::Diverged(detail),
                    (None, _) if !sent.get() && !retry => journal::Outcome::Unchanged(detail),
                    _ => journal::Outcome::Unknown,
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let plan = plan
                    .as_ref()
                    .ok_or_else(|| Error::new("invalid_state", "No plan for this dispatch"))?;
                let v = trade::execute(process, keys, plan, &amount, &sent)?;
                chosen.set(v["chosen"].as_i64());
                Ok(())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt}));
        }
        if name == "hoi4_peace_options" {
            allowed(args, &["states"])?;
            let ids: Vec<i64> = match args.get("states") {
                None => Vec::new(),
                Some(v) => v
                    .as_array()
                    .filter(|a| a.len() <= 16)
                    .and_then(|a| a.iter().map(Value::as_i64).collect::<Option<Vec<_>>>())
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "states must be up to 16 ids")
                    })?,
            };
            if ids.iter().any(|v| !(1..4096).contains(v)) {
                return Err(Error::new("invalid_arguments", "state ids must be 1..4095"));
            }
            let ids: Vec<i32> = ids.into_iter().map(|v| v as i32).collect();
            return peace::options(process, &ids);
        }
        if matches!(
            name,
            "hoi4_peace_take" | "hoi4_peace_submit" | "hoi4_peace_exit"
        ) {
            let take = name == "hoi4_peace_take";
            if take {
                allowed(
                    args,
                    &[
                        "states",
                        "puppet",
                        "release",
                        "force_government",
                        "max_cost",
                        "request_id",
                        "lease_token",
                    ],
                )?;
                refuse_unbuilt_args(name, args)?;
            } else {
                allowed(args, &["request_id", "lease_token"])?;
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let (kind, states, max_cost) = if take {
                let ids = args
                    .get("states")
                    .and_then(Value::as_array)
                    .and_then(|a| a.iter().map(Value::as_i64).collect::<Option<Vec<_>>>())
                    .ok_or_else(|| Error::new("invalid_arguments", "states must be state ids"))?;
                let max_cost = match args.get("max_cost") {
                    None => None,
                    Some(v) => Some(
                        v.as_f64()
                            .filter(|v| *v >= 0.0 && v.is_finite())
                            .ok_or_else(|| {
                                Error::new(
                                    "invalid_arguments",
                                    "max_cost must be a non-negative number",
                                )
                            })?,
                    ),
                };
                (
                    peace::Kind::parse(mgmt::flag(args, "puppet")?, mgmt::flag(args, "release")?)?,
                    peace::validate_states(&ids)?,
                    max_cost,
                )
            } else {
                (peace::Kind::Take, Vec::new(), None)
            };
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let retry = actions.receipt_exists(id);
            let keys = &self.keys;
            let sent = std::cell::Cell::new(false);
            let (plan, before_key) = if retry {
                (None, String::new())
            } else {
                keys.preflight()?;
                match name {
                    "hoi4_peace_take" => {
                        let mut plan = peace::plan_take(process, kind, &states, max_cost)?;
                        // English state names for the conference's own state list.
                        let all = states::names(&mapdata::game_dir(&epoch.game.exe)?)?;
                        plan.names = plan
                            .states
                            .iter()
                            .map(|s| {
                                all.iter()
                                    .find(|(id, _)| id == s)
                                    .map(|(_, n)| n.clone())
                                    .unwrap_or_default()
                            })
                            .collect();
                        (Some(plan), String::new())
                    }
                    "hoi4_peace_submit" => (None, peace::plan_submit(process)?),
                    _ => {
                        peace::plan_exit(process)?;
                        (None, String::new())
                    }
                }
            };
            let score_before = plan.as_ref().and_then(|p| p.score_before);
            let action = match name {
                "hoi4_peace_take" => {
                    json!({"kind":"peace_take","demand":kind.name(),"states":states})
                }
                "hoi4_peace_submit" => json!({"kind":"peace_submit"}),
                _ => json!({"kind":"peace_exit"}),
            };
            let tool = name;
            let mut settle = || {
                use peace::Settle;
                let (verdict, detail) = match tool {
                    "hoi4_peace_take" => {
                        let now = peace::score_now(process)?;
                        (
                            peace::take_settle(score_before, now, sent.get(), retry),
                            json!({"score_before":score_before,"score_now":now}),
                        )
                    }
                    "hoi4_peace_submit" => {
                        let now = peace::header_snapshot(process)?;
                        (
                            peace::submit_settle(&before_key, now.as_deref(), sent.get() || retry),
                            json!({"header_now":now}),
                        )
                    }
                    _ => {
                        let open = peace::is_open(process)?;
                        (
                            if !open {
                                Settle::Reached
                            } else if sent.get() || retry {
                                Settle::Diverged
                            } else {
                                Settle::Unchanged
                            },
                            json!({"conference_open":open}),
                        )
                    }
                };
                Ok(match verdict {
                    Settle::Reached => journal::Outcome::Reached(detail),
                    Settle::Unchanged => journal::Outcome::Unchanged(detail),
                    Settle::Diverged => journal::Outcome::Diverged(detail),
                    Settle::Unknown => journal::Outcome::Unknown,
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                match tool {
                    "hoi4_peace_take" => {
                        let plan = plan.as_ref().ok_or_else(|| {
                            Error::new("invalid_state", "No plan for this dispatch")
                        })?;
                        peace::take(process, keys, plan, &sent).map(|_| ())
                    }
                    "hoi4_peace_submit" => {
                        peace::submit(process, keys, &before_key, &sent).map(|_| ())
                    }
                    _ => peace::exit(process, keys, &sent).map(|_| ()),
                }
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt,"validated":false}));
        }
        if name == "hoi4_event_choose" {
            return self.order_event_choose(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_fleet_mission" || name == "hoi4_fleet_region" {
            let by_mission = name == "hoi4_fleet_mission";
            if by_mission {
                allowed(
                    args,
                    &["task_force", "mission", "request_id", "lease_token"],
                )?;
            } else {
                allowed(
                    args,
                    &[
                        "fleet",
                        "region",
                        "state_id",
                        "remove",
                        "request_id",
                        "lease_token",
                    ],
                )?;
            }
            let text_arg = |key: &str, max: usize| -> Result<String> {
                let v = string(args, key)?;
                if v.trim().is_empty() || v.len() > max || v.chars().any(char::is_control) {
                    return Err(Error::new("invalid_arguments", format!("Invalid {key}")));
                }
                Ok(v.to_string())
            };
            let (subject, detail, state, remove) = if by_mission {
                (
                    text_arg("task_force", 128)?,
                    text_arg("mission", 40)?,
                    0,
                    false,
                )
            } else {
                let state = args
                    .get("state_id")
                    .and_then(Value::as_i64)
                    .filter(|v| (1..4096).contains(v))
                    .ok_or_else(|| Error::new("invalid_arguments", "state_id must be 1..4095"))?
                    as i32;
                (
                    text_arg("fleet", 128)?,
                    text_arg("region", 96)?,
                    state,
                    mgmt::flag(args, "remove")?,
                )
            };
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(if by_mission { 60 } else { 120 }))
                    .min(lease_end),
                stop: None,
            };
            let check_input = || fence.input_check();
            let bounded_keys = self.keys.guarded(&fence, &check_input)?;
            let process: &dyn Process = &fence;
            let retry = actions.receipt_exists(id);
            let keys = &bounded_keys;
            let fleets = navalact::own_fleets(process)?;
            let mission_plan = if by_mission && !retry {
                Some(navalact::plan_mission(&fleets, &subject, &detail)?)
            } else {
                None
            };
            let region_plan = if !by_mission && !retry {
                Some(navalact::plan_region(
                    &fleets, &subject, &detail, state, remove,
                )?)
            } else {
                None
            };
            // in process (family `navy`): the mission bar's command for the task force, or the fleet's
            // region by strategic region id, after the module's checks and the game's own "can do"; the mouse path
            // serves the call when the module refuses for its own reasons
            let mut navy_route = if retry { None } else { inproc::route("navy") };
            let navy_target: Option<(u64, i32)> = if navy_route.is_some() {
                inproc_navy::objects(process).ok().and_then(|objs| {
                    if let Some(plan) = &mission_plan {
                        let (_, _, tf) =
                            navalact::find_task_force(&fleets, &plan.task_force).ok()?;
                        Some((
                            inproc_navy::task_force_object(&fleets, &objs, tf)?,
                            plan.code,
                        ))
                    } else {
                        let plan = region_plan.as_ref()?;
                        let f = fleets.iter().find(|f| f.name == plan.fleet)?;
                        Some((
                            inproc_navy::fleet_object(&fleets, &objs, f)?,
                            inproc_navy::region_id(process, &plan.region)?,
                        ))
                    }
                })
            } else {
                None
            };
            if navy_target.is_none() {
                navy_route = None;
            }
            let had_navy_route = navy_route.is_some();
            if !retry && !had_navy_route {
                bounded_keys.preflight()?;
            }
            let navy_posted: std::cell::Cell<Option<Instant>> = std::cell::Cell::new(None);
            let navy_reply: std::cell::RefCell<Option<Value>> = std::cell::RefCell::new(None);
            let action = if by_mission {
                json!({"kind":"fleet_mission","task_force":subject,"mission":detail})
            } else {
                json!({"kind":"fleet_region","fleet":subject,"region":detail,"state_id":state,"remove":remove})
            };
            let target_code = navalact::MISSIONS
                .iter()
                .find(|m| m.0 == detail)
                .map(|m| m.2)
                .unwrap_or(-1);
            let before_code = mission_plan.as_ref().map(|p| p.before_code);
            let had_region = region_plan.as_ref().map(|p| p.remove);
            let info = std::cell::RefCell::new(Value::Null);
            let mut settle = || {
                if by_mission {
                    let now = navalact::mission_code_now(process, &subject)?;
                    let verdict = match (retry, now) {
                        (true, Some(c)) if c == target_code => settle::Verdict::Reached,
                        (true, Some(_)) => settle::Verdict::Unchanged,
                        _ => navalact::settle_mission(before_code.unwrap_or(-1), now, target_code),
                    };
                    let early = navy_posted
                        .get()
                        .is_some_and(|t| t.elapsed() < inproc::IPC_SETTLE);
                    if early && verdict == settle::Verdict::Unchanged {
                        return Ok(journal::Outcome::Unknown);
                    }
                    Ok(verdict.outcome(json!({"task_force":subject,"mission_code":now})))
                } else {
                    let now = navalact::region_present_now(process, &subject, &detail)?;
                    let want_present = !remove;
                    let verdict = match (retry, now) {
                        (true, Some(h)) if h == want_present => settle::Verdict::Reached,
                        (true, Some(_)) => settle::Verdict::Unchanged,
                        _ => {
                            navalact::settle_region(had_region.unwrap_or(false), now, want_present)
                        }
                    };
                    let early = navy_posted
                        .get()
                        .is_some_and(|t| t.elapsed() < inproc::IPC_SETTLE);
                    if early && verdict == settle::Verdict::Unchanged {
                        return Ok(journal::Outcome::Unknown);
                    }
                    Ok(verdict.outcome(json!({"fleet":subject,"region":detail,"present":now})))
                }
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if retry {
                    return Err(Error::new(
                        "action_uncertain",
                        "A retried request is never dispatched again",
                    ));
                }
                if let Some((object, value)) = navy_target {
                    let reply = module_in_process(&mut navy_route, |ch| {
                        Ok(if by_mission {
                            inproc_navy::mission(ch, &[object], value)
                        } else {
                            inproc_navy::region(ch, object, value, remove)
                        })
                    })?;
                    if let Some(r) = reply {
                        navy_posted.set(Some(Instant::now()));
                        *navy_reply.borrow_mut() = Some(r);
                        return Ok(());
                    }
                }
                if had_navy_route {
                    keys.preflight()?;
                }
                *info.borrow_mut() = match (&mission_plan, &region_plan) {
                    (Some(plan), _) => navalact::set_mission(process, keys, plan)?,
                    (_, Some(plan)) => navalact::region_op(process, keys, plan)?,
                    _ => return Err(Error::new("invalid_arguments", "No plan")),
                };
                Ok(())
            };
            let receipt =
                actions.execute_with(id, &epoch, action, &mut settle, &mut dispatch, true)?;
            let after = navalact::own_fleets(process).ok();
            return Ok(
                json!({"receipt":receipt,"result":*info.borrow(),"in_process":navy_reply.into_inner(),
                "fleets_after":after.map(|f| f.iter().map(|f| json!({"fleet":f.name.trim(),
                    "regions":f.regions.iter().map(|r| &r.1).collect::<Vec<_>>(),
                    "task_forces":f.task_forces.iter().map(|t| json!({"task_force":t.name,"mission":naval::mission_name(t.mission_code)})).collect::<Vec<_>>()})).collect::<Vec<_>>())}),
            );
        }
        if name == "hoi4_fleet_admiral" {
            allowed(
                args,
                &[
                    "fleet",
                    "admiral",
                    "unassign",
                    "list",
                    "request_id",
                    "lease_token",
                ],
            )?;
            let text_arg = |key: &str, max: usize| -> Result<String> {
                let v = string(args, key)?;
                if v.trim().is_empty() || v.len() > max || v.chars().any(char::is_control) {
                    return Err(Error::new("invalid_arguments", format!("Invalid {key}")));
                }
                Ok(v.to_string())
            };
            let fleet = text_arg("fleet", 128)?;
            let list = mgmt::flag(args, "list")?;
            let unassign = mgmt::flag(args, "unassign")?;
            let admiral = match args.get("admiral") {
                Some(_) => Some(text_arg("admiral", 96)?),
                None => None,
            };
            if list && (unassign || admiral.is_some()) {
                return Err(Error::new(
                    "invalid_arguments",
                    "list takes no admiral or unassign",
                ));
            }
            if !list && unassign == admiral.is_some() {
                return Err(Error::new(
                    "invalid_arguments",
                    "Give exactly one of admiral or unassign:true",
                ));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(90)).min(lease_end),
                stop: None,
            };
            let check_input = || fence.input_check();
            let bounded_keys = self.keys.guarded(&fence, &check_input)?;
            let process: &dyn Process = &fence;
            let keys = &bounded_keys;
            let fleets = navalact::own_fleets(process)?;
            if list {
                let Some(found) = fleets
                    .iter()
                    .find(|f| f.name.trim().eq_ignore_ascii_case(fleet.trim()))
                else {
                    return Err(Error::new("fleet_unknown", "No own fleet with this name"));
                };
                bounded_keys.preflight()?;
                let order: Vec<String> = fleets.iter().map(|f| f.name.clone()).collect();
                let rows = navalact::list_admirals(process, keys, &found.name, &order)?;
                return Ok(json!({"fleet":found.name.trim(),"current":found.admiral,
                    "admirals":rows.iter().map(|a| json!({"name":a.name,"skill":a.skill})).collect::<Vec<_>>()}));
            }
            let retry = actions.receipt_exists(id);
            let plan = if retry {
                None
            } else {
                Some(navalact::plan_admiral(&fleets, &fleet, admiral.as_deref())?)
            };
            // in process (family `navy`): the commander list's command (the fleet, the admiral or none)
            let mut navy_route = if retry { None } else { inproc::route("navy") };
            let navy_target: Option<(u64, Option<u64>)> = match (&plan, navy_route.is_some()) {
                (Some(p), true) => inproc_navy::objects(process).ok().and_then(|objs| {
                    let f = fleets.iter().find(|f| f.name == p.fleet)?;
                    let fo = inproc_navy::fleet_object(&fleets, &objs, f)?;
                    match &p.admiral {
                        Some(a) => Some((fo, Some(inproc_navy::admiral_object(&objs, a)?))),
                        None => Some((fo, None)),
                    }
                }),
                _ => None,
            };
            if navy_target.is_none() {
                navy_route = None;
            }
            let had_navy_route = navy_route.is_some();
            let navy_posted: std::cell::Cell<Option<Instant>> = std::cell::Cell::new(None);
            let navy_reply: std::cell::RefCell<Option<Value>> = std::cell::RefCell::new(None);
            if !retry && !had_navy_route {
                bounded_keys.preflight()?;
            }
            let before = fleets
                .iter()
                .find(|f| f.name.trim().eq_ignore_ascii_case(fleet.trim()))
                .and_then(|f| f.admiral.clone());
            let want = admiral.clone();
            let action =
                json!({"kind":"fleet_admiral","fleet":fleet,"admiral":admiral,"unassign":unassign});
            let info = std::cell::RefCell::new(Value::Null);
            let mut settle = || {
                let now = navalact::admiral_now(process, &fleet)?;
                let verdict = if retry {
                    match &now {
                        Some(n)
                            if n.as_deref().map(str::trim).map(str::to_lowercase)
                                == want.as_deref().map(str::trim).map(str::to_lowercase) =>
                        {
                            settle::Verdict::Reached
                        }
                        Some(_) => settle::Verdict::Unchanged,
                        None => settle::Verdict::Unknown,
                    }
                } else {
                    navalact::settle_admiral(&before, now.as_ref(), &want)
                };
                let early = navy_posted
                    .get()
                    .is_some_and(|t| t.elapsed() < inproc::IPC_SETTLE);
                if early && verdict == settle::Verdict::Unchanged {
                    return Ok(journal::Outcome::Unknown);
                }
                Ok(verdict.outcome(json!({"fleet":fleet,"admiral":now})))
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let Some(plan) = &plan else {
                    return Err(Error::new(
                        "action_uncertain",
                        "A retried request is never dispatched again",
                    ));
                };
                if let Some((fo, admiral)) = navy_target {
                    let reply = module_in_process(&mut navy_route, |ch| {
                        Ok(inproc_navy::leader(ch, fo, admiral))
                    })?;
                    if let Some(r) = reply {
                        navy_posted.set(Some(Instant::now()));
                        *navy_reply.borrow_mut() = Some(r);
                        return Ok(());
                    }
                }
                if had_navy_route {
                    keys.preflight()?;
                }
                *info.borrow_mut() = navalact::assign_admiral(process, keys, plan)?;
                Ok(())
            };
            let receipt =
                actions.execute_with(id, &epoch, action, &mut settle, &mut dispatch, true)?;
            return Ok(
                json!({"receipt":receipt,"result":*info.borrow(),"in_process":navy_reply.into_inner()}),
            );
        }
        if name == "hoi4_fleet_create" {
            allowed(args, &["task_force", "request_id", "lease_token"])?;
            let tf = string(args, "task_force")?;
            if tf.trim().is_empty() || tf.len() > 128 || tf.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid task_force"));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                until: (Instant::now() + Duration::from_secs(60)).min(lease_end),
                stop: None,
            };
            let check_input = || fence.input_check();
            let bounded_keys = self.keys.guarded(&fence, &check_input)?;
            let process: &dyn Process = &fence;
            let keys = &bounded_keys;
            let retry = actions.receipt_exists(id);
            let fleets = navalact::own_fleets(process)?;
            let plan = if retry {
                None
            } else {
                Some(navalact::plan_create(&fleets, tf)?)
            };
            if !retry {
                bounded_keys.preflight()?;
            }
            let action = json!({"kind":"fleet_create","task_force":tf});
            let info = std::cell::RefCell::new(Value::Null);
            let count_before = fleets.len();
            let mut settle = || {
                let now = navalact::own_fleets(process)?;
                let verdict = match &plan {
                    Some(p) => navalact::settle_create(&now, p),
                    None => {
                        let alone = now.iter().any(|f| {
                            f.task_forces.len() == 1
                                && f.task_forces[0].name.trim().eq_ignore_ascii_case(tf.trim())
                        });
                        if alone && now.len() > 1 {
                            settle::Verdict::Reached
                        } else {
                            settle::Verdict::Unchanged
                        }
                    }
                };
                let _ = count_before;
                Ok(verdict.outcome(
                    json!({"fleets":now.iter().map(|f| f.name.trim()).collect::<Vec<_>>()}),
                ))
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let Some(plan) = &plan else {
                    return Err(Error::new(
                        "action_uncertain",
                        "A retried request is never dispatched again",
                    ));
                };
                *info.borrow_mut() = navalact::create_fleet(process, keys, plan)?;
                Ok(())
            };
            let receipt =
                actions.execute_with(id, &epoch, action, &mut settle, &mut dispatch, true)?;
            return Ok(json!({"receipt":receipt,"result":*info.borrow()}));
        }
        if name == "hoi4_navy_ui" {
            allowed(
                args,
                &[
                    "op",
                    "root",
                    "path",
                    "depth",
                    "index",
                    "items",
                    "x",
                    "y",
                    "code",
                    "letter",
                    "pixels",
                    "lease_token",
                ],
            )?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let op = string(args, "op")?;
            let num = |k: &str| args.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            return match op {
                "dump" => navalui::dump(process, args),
                "click" => {
                    self.keys.preflight()?;
                    self.keys
                        .click(navalui::GAME, num("x"), num("y"))
                        .map(|p| json!({"clicked":format!("{p:?}")}))
                }
                "shiftclick" => {
                    self.keys.preflight()?;
                    self.keys
                        .shift_click(navalui::GAME, num("x"), num("y"))
                        .map(|p| json!({"shift_clicked":format!("{p:?}")}))
                }
                "rclick" => {
                    self.keys.preflight()?;
                    self.keys
                        .right_click(navalui::GAME, num("x"), num("y"))
                        .map(|p| json!({"rclicked":format!("{p:?}")}))
                }
                "code" => {
                    self.keys.preflight()?;
                    self.keys
                        .press_code(num("code") as u16)
                        .map(|_| json!({"pressed":num("code")}))
                }
                "control" => {
                    let code = args.get("code").and_then(Value::as_u64).unwrap_or(0) as u16;
                    self.keys.press_control(code)?;
                    Ok(json!({"pressed_control": code}))
                }
                "letter" => {
                    self.keys.preflight()?;
                    let c = string(args, "letter")?.chars().next().unwrap_or('z');
                    self.keys
                        .press(Key::letter(c)?)
                        .map(|_| json!({"pressed":c.to_string()}))
                }
                "escape" => {
                    self.keys.preflight()?;
                    self.keys
                        .press(Key::Escape)
                        .map(|_| json!({"pressed":"escape"}))
                }
                // DEBUG: one wing (`root`) toward one army (`path`) in ONE call (a new call drops
                // the wing selection): `index` 0 left click the icon above the card, 1 right
                // click the portrait, 2 right click the icon; returns the words that changed.
                "attach" => {
                    self.keys.preflight()?;
                    let wing = string(args, "root")?.to_string();
                    let army = string(args, "path")?.to_string();
                    let how = args.get("index").and_then(Value::as_u64).unwrap_or(0);
                    let words = |p: &dyn Process| -> Result<(u64, Vec<u64>)> {
                        let w = ui::read(p, |r, i| airact::own_wing(r, i, &wing))?
                            .ok_or_else(|| Error::new("wing_unknown", "No such wing"))?;
                        let b = p.read(w.address, 0xa00)?;
                        Ok((
                            w.address,
                            b.chunks(8)
                                .map(|c| {
                                    let mut x = [0u8; 8];
                                    x[..c.len()].copy_from_slice(c);
                                    u64::from_le_bytes(x)
                                })
                                .collect(),
                        ))
                    };
                    let (wa, w0) = words(process)?;
                    let (ga, a0) = armies::debug_army_words(process, &army, 0x3000)?;
                    air::select_wing(process, &self.keys, &wing)?;
                    let card = armies::shown_card(process, &self.keys, &army)?;
                    let (cx, cy) = card.center();
                    let icon = (cx, f64::from(card.y) - 50.0);
                    crate::phase::sleep(Duration::from_millis(300));
                    match how {
                        1 => {
                            self.keys.right_click(navalui::GAME, cx, cy)?;
                        }
                        2 => {
                            self.keys.right_click(navalui::GAME, icon.0, icon.1)?;
                        }
                        _ => {
                            self.keys.click(navalui::GAME, icon.0, icon.1)?;
                        }
                    }
                    crate::phase::sleep(Duration::from_millis(900));
                    let (_, w1) = words(process)?;
                    let (_, a1) = armies::debug_army_words(process, &army, 0x3000)?;
                    let diff = |a: &[u64], b: &[u64]| -> Vec<String> {
                        a.iter()
                            .zip(b)
                            .enumerate()
                            .filter(|(_, (x, y))| x != y)
                            .map(|(k, (x, y))| format!("{:#x}: {x:#x} -> {y:#x}", k * 8))
                            .take(24)
                            .collect()
                    };
                    let refs: Vec<String> = a1
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| **v == wa)
                        .map(|(k, _)| format!("{:#x}", k * 8))
                        .collect();
                    Ok(
                        json!({"wing_at": format!("{wa:#x}"), "army_at": format!("{ga:#x}"),
                        "clicked": [icon.0, icon.1, cx, cy, how], "wing_diff": diff(&w0, &w1),
                        "army_diff": diff(&a0, &a1), "army_refs_wing": refs}),
                    )
                }
                "find" => {
                    self.keys.preflight()?;
                    ui::find_state(process, &self.keys, num("x") as i32)
                        .map(|_| json!({"found":num("x")}))
                }
                "scroll" => {
                    self.keys.preflight()?;
                    self.keys
                        .scroll(navalui::GAME, (num("x"), num("y")), num("pixels") as i32)
                        .map(|_| json!({"scrolled":num("pixels")}))
                }
                _ => Err(Error::new("invalid_arguments", "Unknown op")),
            };
        }
        if name == "hoi4_air_wings" {
            allowed(args, &["lease_token"])?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            self.keys.preflight()?;
            return air::list(process, &self.keys);
        }
        if name == "hoi4_air_attach" {
            allowed(
                args,
                &["wings", "army", "no_mouse", "request_id", "lease_token"],
            )?;
            let wings: Vec<String> = args
                .get("wings")
                .and_then(Value::as_array)
                .filter(|a| (1..=24).contains(&a.len()))
                .ok_or_else(|| Error::new("invalid_arguments", "wings must list 1..24 wing names"))?
                .iter()
                .map(|v| {
                    v.as_str()
                        .filter(|t| {
                            !t.is_empty() && t.len() <= 128 && !t.chars().any(char::is_control)
                        })
                        .map(str::to_string)
                        .ok_or_else(|| Error::new("invalid_arguments", "Invalid wing name"))
                })
                .collect::<Result<_>>()?;
            let army = airact::text_arg(args, "army", 128)?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            // live -zq matrix: journalled like every order (intent before input, outcome from the wings' links)
            let retry = actions.receipt_exists(id);
            let before = airattach::linked(process, &wings, &army)?;
            let action = json!({"kind":"air_attach","army":army,"wings":wings});
            let no_mouse = args.get("no_mouse").and_then(Value::as_bool) == Some(true);
            let mut reply: Option<Value> = None;
            let mut settle = || {
                let now = airattach::linked(process, &wings, &army)?;
                let on = now.iter().filter(|(_, l)| *l).count();
                let detail = json!({"army":army,"attached":on,"of":wings.len(),
                    "wings":now.iter().map(|(w, l)| json!({"wing":w,"attached":l})).collect::<Vec<_>>()});
                Ok(if on == wings.len() {
                    journal::Outcome::Reached(detail)
                } else if now == before && !retry {
                    journal::Outcome::Unchanged(detail)
                } else {
                    journal::Outcome::Diverged(detail)
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                // in process (family airwing): the army card's command, Attach(wing, army), one per wing
                if let Some(mut ch) = inproc::route("airwing") {
                    if let Some(v) = airattach::attach_inprocess(process, &mut ch, &wings, &army)? {
                        reply = Some(v);
                        return Ok(());
                    }
                    // the war turn's air orders do not fall back to the mouse
                    if no_mouse {
                        return Err(inproc::mouse_declined("the attach of these wings"));
                    }
                }
                self.keys.preflight()?;
                reply = Some(airattach::attach(process, &self.keys, &wings, &army)?);
                Ok(())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            let mut out = reply.unwrap_or_else(|| json!({"army": army}));
            out["receipt"] = serde_json::to_value(&receipt).unwrap_or(Value::Null);
            return Ok(out);
        }
        if name == "hoi4_air_region_probe" {
            allowed(args, &["state_id", "region", "lease_token"])?;
            let (state, _) = airact::resolve_region(
                process,
                args.get("state_id")
                    .map(|_| airact::state_arg(args, "state_id"))
                    .transpose()?,
                args.get("region")
                    .map(|_| airact::region_arg(args))
                    .transpose()?,
            )?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            self.keys.preflight()?;
            return airact::probe_region(process, &self.keys, state);
        }
        if matches!(
            name,
            "hoi4_air_mission"
                | "hoi4_air_rebase"
                | "hoi4_air_wing_create"
                | "hoi4_air_wing_disband"
                | "hoi4_air_hold"
                | "hoi4_air_wing_split"
                | "hoi4_air_wing_merge"
        ) {
            return self.order_air(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority: &*authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_state_slots" {
            allowed(args, &["state_ids", "view", "lease_token"])?;
            let ids: Vec<i32> = args
                .get("state_ids")
                .and_then(Value::as_array)
                .filter(|a| (1..=12).contains(&a.len()))
                .ok_or_else(|| Error::new("invalid_arguments", "state_ids must list 1..12 ids"))?
                .iter()
                .map(|v| {
                    v.as_i64()
                        .filter(|v| (1..4096).contains(v))
                        .map(|v| v as i32)
                        .ok_or_else(|| Error::new("invalid_arguments", "state id must be 1..4095"))
                })
                .collect::<Result<_>>()?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            if args.get("view").and_then(Value::as_bool) != Some(true) {
                // The memory route: no state is opened (a large country is not walked).
                let exe = &process
                    .identity()
                    .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
                    .exe;
                return state_table::slots_of(process, &mapdata::game_dir(exe)?, &ids);
            }
            self.keys.preflight()?;
            return stateslots::read_states(process, &self.keys, &ids);
        }
        if name == "hoi4_occupation_law" {
            allowed(
                args,
                &["law", "via_state", "state", "request_id", "lease_token"],
            )?;
            if args.get("state").is_some() {
                // the law of ONE state, the state view's own command through the module's occupation
                // family (HOI4_BACKEND=inprocess with occupation opted in, until S40-OCCSTATE passes); without the
                // family it stays not_yet_built below
                if let Some(ch) = inproc::route("occupation") {
                    return occupation_state_law(args, process, guard, authority, actions, ch);
                }
            }
            refuse_unbuilt_args(name, args)?;
            let law = string(args, "law")?;
            if law.is_empty()
                || law.len() > 96
                || !law.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(Error::new(
                    "invalid_arguments",
                    "Invalid occupation law key",
                ));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let exe = &process
                .identity()
                .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
                .exe;
            let dir = mapdata::game_dir(exe)?;
            // The law's row in the Default Law list, from the game files and the laws the game
            // shows the player (refused before any input when it cannot be placed).
            let row = {
                let read = occupation::occupation(process, &dir, &serde_json::Map::new())?;
                let (_, rows) = occupation_laws(exe, &read)?;
                occlaw::row_of(&rows, law)
            };
            let read_now = || -> Result<(Option<String>, Option<i32>)> {
                let v = occupation::occupation(process, &dir, &serde_json::Map::new())?;
                let current = v["player_occupation_law"]["key"]
                    .as_str()
                    .map(str::to_string);
                let state = v["states"].as_array().and_then(|a| {
                    a.iter()
                        .find(|s| s["resistance_active"].as_bool() == Some(true))
                        .and_then(|s| s["state_id"].as_i64())
                        .map(|x| x as i32)
                });
                Ok((current, state))
            };
            let (current, first_state) = read_now()?;
            let via = args
                .get("via_state")
                .and_then(Value::as_i64)
                .map(|x| x as i32)
                .or(first_state);
            if !actions.receipt_exists(id) {
                if current.as_deref() == Some(law) {
                    // A terminal receipt like every other action: a reply without one is taken
                    // by the executor as uncertain and sent again.
                    let action = json!({"kind":"occupation_law","law":law,"via_state":via});
                    return Ok(json!({"receipt": {"status": "Verified", "action": action,
                        "detail": {"law": law, "wanted": law,
                            "note": "already in force: nothing was sent"}},
                        "already": true, "law": law}));
                }
                if via.is_none() {
                    return Err(Error::new(
                        "invalid_target",
                        "No occupied or resisting state to open the occupation view from; pass via_state",
                    ));
                }
                if let Err(e) = &row {
                    return Err(Error::new(e.code, e.message.clone()));
                }
                self.keys.preflight()?;
            }
            let action = json!({"kind":"occupation_law","law":law,"via_state":via});
            let keys = &self.keys;
            let before = current.clone();
            let mut settle = || {
                let (now, _) = read_now()?;
                let detail = json!({"law":now,"wanted":law});
                Ok(readback::setting(
                    now.as_deref(),
                    law,
                    before.as_deref(),
                    false,
                    detail,
                ))
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let result = match &row {
                    Ok(row) => occlaw::set_default(process, keys, via.unwrap_or(0), *row),
                    Err(e) => Err(Error::new(e.code, e.message.clone())),
                };
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                while std::time::Instant::now() < deadline
                    && read_now().ok().and_then(|x| x.0).as_deref() != Some(law)
                {
                    crate::phase::sleep(std::time::Duration::from_millis(150));
                }
                occlaw::close(process, keys);
                result
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt}));
        }
        if name == camera::TOOL {
            allowed(
                args,
                &[
                    "auto",
                    "hour",
                    "enabled",
                    "park",
                    "goto",
                    "pan",
                    "lease_token",
                ],
            )?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            return camera::run(process, &*self.keys, &Value::Object(args.clone()));
        }
        if name == daynight::TOOL {
            allowed(args, &["on", "lease_token"])?;
            let want_on = args.get("on").and_then(Value::as_bool).unwrap_or(false);
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            return daynight::run(&self.keys, want_on);
        }
        if name == "hoi4_map_mode" {
            allowed(args, &["mode", "lease_token"])?;
            // macOS virtual key codes of F1..F10 (the game's map mode shortcuts, mapped live).
            let (key, code) = match string(args, "mode")? {
                "political" => ("F1", 122),
                "naval" => ("F2", 120),
                "air" => ("F3", 99),
                "supply" => ("F4", 118),
                "terrain" => ("F5", 96),
                "resistance" => ("F6", 97),
                "compliance" => ("F7", 98),
                "resources" => ("F8", 100),
                "air_raids" => ("F9", 101),
                "factions" => ("F10", 109),
                _ => return Err(Error::new("invalid_arguments", "Unknown map mode")),
            };
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            self.keys.preflight()?;
            let by = mapmode::press_slot(process, &*self.keys, code)?;
            return Ok(
                json!({"mode": string(args, "mode")?, "key": key, "by": by, "read_back": false}),
            );
        }
        if name == "hoi4_division_disband" {
            allowed(args, &["army", "divisions", "request_id", "lease_token"])?;
            let army = string(args, "army")?;
            if army.is_empty() || army.len() > 128 || army.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid army name"));
            }
            let ids: Vec<String> = args
                .get("divisions")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .filter(|v: &Vec<String>| !v.is_empty() && v.len() <= 24)
                .ok_or_else(|| Error::new("invalid_arguments", "divisions: 1..24 division ids"))?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            if !actions.receipt_exists(id) {
                self.keys.preflight()?;
            }
            let action = json!({"kind":"division_disband","army":army,"divisions":ids});
            let keys = &self.keys;
            let mut settle = || {
                let view = armies::armies(process)?;
                let present: Vec<&String> = ids
                    .iter()
                    .filter(|d| {
                        view["armies"].as_array().into_iter().flatten().any(|a| {
                            a["divisions"]
                                .as_array()
                                .is_some_and(|v| v.iter().any(|x| x.as_str() == Some(d.as_str())))
                        }) || view["unassigned"]
                            .as_array()
                            .is_some_and(|v| v.iter().any(|x| x.as_str() == Some(d.as_str())))
                    })
                    .collect();
                let detail = json!({"army":army,"divisions":ids,"still_present":present});
                Ok(if present.is_empty() {
                    journal::Outcome::Reached(detail)
                } else if present.len() == ids.len() {
                    journal::Outcome::Unchanged(detail)
                } else {
                    journal::Outcome::Diverged(detail)
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                armies::disband(process, keys, army, &ids)
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt}));
        }
        if name == "hoi4_army_detach" {
            return self.order_army_detach(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority: &*authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_army_rename" {
            allowed(
                args,
                &["army", "name", "division", "request_id", "lease_token"],
            )?;
            let army = string(args, "army")?;
            let new_name = string(args, "name")?;
            let division = args.get("division").and_then(Value::as_str);
            if army.is_empty() || army.len() > 128 || army.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid army name"));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            if !actions.receipt_exists(id) {
                let view = armies::armies(process)?;
                if let Some(refusal) = armies::rename_refusal(&view, army, new_name, division) {
                    return Err(refusal);
                }
            }
            let mut units_route = inproc::route("units");
            let had_route = units_route.is_some();
            if !actions.receipt_exists(id) && !had_route {
                self.keys.preflight()?;
            }
            let action =
                json!({"kind":"army_rename","army":army,"name":new_name,"division":division});
            let keys = &self.keys;
            // the module posts the rename into the game's command queue and the game runs it on
            // its own thread later: a read that still shows the old name is read again until
            // armies::exercise::RUN_WAIT has passed since the first read (a 1936 bed: the first
            // read, 66 ms after the post, closed a rename the game took NotApplied; the lane then
            // named nothing and the plan's roles kept the old name). With `division`, the army is
            // the one holding that division (its identity), whatever the other armies are named.
            let first_read: std::cell::Cell<Option<std::time::Instant>> =
                std::cell::Cell::new(None);
            let mut settle = || {
                let view = armies::armies(process)?;
                let names = match division {
                    Some(d) => armies::name_of_division_army(&view, d)
                        .into_iter()
                        .collect(),
                    None => army_and_group_names(&view),
                };
                let body = json!({"army":army,"name":new_name,"division":division,"now":names});
                let first = first_read.get().unwrap_or_else(std::time::Instant::now);
                first_read.set(Some(first));
                Ok(match readback::renamed(&names, army, new_name, body) {
                    journal::Outcome::Unchanged(_)
                        if first.elapsed() < armies::exercise::RUN_WAIT =>
                    {
                        journal::Outcome::Unknown
                    }
                    o => o,
                })
            };
            let mut units_reply = None;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if army == new_name {
                    return Ok(());
                }
                units_reply = module_in_process(&mut units_route, |ch| {
                    let g = ui::read(process, |r, i| match division {
                        Some(d) => armies::group_of_division(r, i, army, d),
                        None => armies::group_address(r, i, army),
                    })?;
                    Ok(inproc_units::rename(ch, g, new_name))
                })?;
                if units_reply.is_some() {
                    return Ok(());
                }
                if had_route {
                    keys.preflight()?;
                }
                armies::rename(process, keys, army, new_name)
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(with_inproc(receipt, units_reply));
        }
        if name == "hoi4_army_motorization" {
            allowed(args, &["army", "level", "request_id", "lease_token"])?;
            let army = string(args, "army")?;
            if army.is_empty() || army.len() > 128 || army.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid army name"));
            }
            let level = args
                .get("level")
                .and_then(Value::as_u64)
                .filter(|v| *v <= 2)
                .ok_or_else(|| Error::new("invalid_arguments", "level must be 0, 1 or 2"))?
                as u32;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            if !actions.receipt_exists(id) {
                ui::read(process, |r, i| armies::motorization(r, i, army)).map_err(|_| {
                    Error::new(
                        "army_unknown",
                        "No own army has this name (see hoi4_armies)",
                    )
                })?;
                self.keys.preflight()?;
            }
            let action = json!({"kind":"army_motorization","army":army,"level":level});
            let keys = &self.keys;
            let mut settle = || {
                let now = ui::read(process, |r, i| armies::motorization(r, i, army))?;
                let body = json!({"army":army,"motorization":now});
                Ok(if now == level {
                    journal::Outcome::Reached(body)
                } else {
                    journal::Outcome::Diverged(body)
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                armies::set_motorization(process, keys, army, level)
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt}));
        }
        if name == "hoi4_army_merge" {
            allowed(args, &["source", "target", "request_id", "lease_token"])?;
            let source = string(args, "source")?;
            let target = string(args, "target")?;
            for v in [source, target] {
                if v.is_empty() || v.len() > 128 || v.chars().any(char::is_control) {
                    return Err(Error::new("invalid_arguments", "Invalid army name"));
                }
            }
            if source == target {
                return Err(Error::new(
                    "invalid_arguments",
                    "source and target are the same army",
                ));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let action = json!({"kind":"army_merge","source":source,"target":target});
            let keys = &self.keys;
            let view = armies::armies(process)?;
            let before = settle::Roster::from_view(&view);
            if !actions.receipt_exists(id) {
                let size = |name: &str| {
                    view["armies"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|a| a["army"].as_str() == Some(name))
                        .map(|a| a["division_count"].as_u64().unwrap_or(0))
                };
                let (Some(a), Some(b)) = (size(source), size(target)) else {
                    return Err(Error::new(
                        "army_unknown",
                        "Both armies must be own armies (names as hoi4_armies lists them)",
                    ));
                };
                if a + b > armies::ARMY_CAP as u64 {
                    return Err(Error::new(
                        "over_cap",
                        format!("{source} ({a}) + {target} ({b}) would exceed {} divisions; split first", armies::ARMY_CAP),
                    ));
                }
            }
            let mut units_route = inproc::route("units");
            let had_route = units_route.is_some();
            if !actions.receipt_exists(id) && !had_route {
                self.keys.preflight()?;
            }
            let merge_noted = std::cell::Cell::new(false);
            let mut settle = || {
                if merge_noted.get() {
                    return Ok(journal::Outcome::Unknown);
                }
                let now = armies::armies(process)?;
                Ok(
                    settle::army_merge(&before, &settle::Roster::from_view(&now), source, target)
                        .outcome(now),
                )
            };
            let mut units_reply = None;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                // every division of the source into the target (the right click on its card), one command
                units_reply = module_in_process(&mut units_route, |ch| {
                    let (s, t) = ui::read(process, |r, i| {
                        Ok((
                            armies::group_address(r, i, source)?,
                            armies::group_address(r, i, target)?,
                        ))
                    })?;
                    let divs = ui::read(process, |r, i| armies::group_division_ptrs(r, i, s))?;
                    Ok(inproc_units::transfer(ch, t, &divs))
                })?;
                if units_reply.is_some() {
                    if crate::image::verdict_mode() == crate::image::VerdictMode::Defer {
                        let moving: Vec<String> = view["armies"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|a| a["army"].as_str() == Some(source))
                            .and_then(|a| a["divisions"].as_array())
                            .into_iter()
                            .flatten()
                            .filter_map(|d| d.as_str().map(str::to_string))
                            .collect();
                        if !moving.is_empty() {
                            crate::image::note_expect(membership_judge::expect(
                                source,
                                &moving,
                                Some(target),
                                false,
                            ));
                            merge_noted.set(true);
                        }
                    }
                    return Ok(());
                }
                if had_route {
                    keys.preflight()?;
                }
                armies::merge(process, keys, source, target)
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(with_inproc(receipt, units_reply));
        }
        if name == "hoi4_army_gather" {
            allowed(args, &["army", "max", "request_id", "lease_token"])?;
            let target = args.get("army").and_then(Value::as_str);
            if let Some(v) = target {
                if v.is_empty() || v.len() > 128 || v.chars().any(char::is_control) {
                    return Err(Error::new("invalid_arguments", "Invalid army name"));
                }
            }
            let max = args
                .get("max")
                .and_then(Value::as_u64)
                .unwrap_or(armies::ARMY_CAP as u64) as usize;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let action = json!({"kind":"army_gather","army":target,"max":max});
            let keys = &self.keys;
            let view = armies::armies(process)?;
            let before = settle::Roster::from_view(&view);
            if !actions.receipt_exists(id) {
                self.keys.preflight()?;
            }
            let mut settle = || {
                let now = armies::armies(process)?;
                Ok(
                    settle::army_gather(&before, &settle::Roster::from_view(&now), target)
                        .outcome(now),
                )
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                armies::gather(process, keys, target, max).map(|_| ())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt}));
        }
        if name == "hoi4_army_split" {
            allowed(args, &["army", "count", "request_id", "lease_token"])?;
            let army = string(args, "army")?;
            if army.is_empty() || army.len() > 128 || army.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid army name"));
            }
            let count = args
                .get("count")
                .and_then(Value::as_u64)
                .filter(|v| (1..=19).contains(v))
                .ok_or_else(|| Error::new("invalid_arguments", "count must be 1..19"))?
                as usize;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let retry = actions.receipt_exists(id);
            let mut units_route = inproc::route("units");
            let had_route = units_route.is_some();
            if !retry && !had_route {
                self.keys.preflight()?;
            }
            let action = json!({"kind":"army_split","army":army,"count":count});
            let keys = &self.keys;
            let verified = std::cell::Cell::new(false);
            let before = settle::Roster::from_view(&armies::armies(process)?);
            let mut settle = || {
                let now = armies::armies(process)?;
                Ok(if verified.get() {
                    journal::Outcome::Reached(now)
                } else {
                    let verdict =
                        settle::army_split(&before, &settle::Roster::from_view(&now), army, count);
                    verdict.outcome(now)
                })
            };
            let mut units_reply = None;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                // the army's first `count` divisions (the roster's order) as one new army, one command
                units_reply = module_in_process(&mut units_route, |ch| {
                    let view = armies::armies(process)?;
                    let ids = armies::first_divisions(&view, army, count).ok_or_else(|| {
                        Error::new(
                            "army_unknown",
                            "No own army with this name and that many divisions",
                        )
                    })?;
                    let divs = ui::read(process, |r, i| armies::division_ptrs(r, i, &ids))?;
                    Ok(inproc_units::new_army(ch, &divs))
                })?;
                if units_reply.is_some() {
                    return Ok(());
                }
                if had_route {
                    keys.preflight()?;
                }
                armies::split(process, keys, army, count)?;
                verified.set(true);
                Ok(())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(with_inproc(receipt, units_reply));
        }
        if name == "hoi4_army_group_create" {
            allowed(args, &["armies", "group", "request_id", "lease_token"])?;
            let join = match args.get("group") {
                None | Some(Value::Null) => None,
                Some(Value::String(g))
                    if !g.is_empty() && g.len() <= 128 && !g.chars().any(char::is_control) =>
                {
                    Some(g.clone())
                }
                Some(_) => return Err(Error::new("invalid_arguments", "Invalid army group name")),
            };
            let least = if join.is_some() { 1 } else { 2 };
            let names: Vec<String> = args
                .get("armies")
                .and_then(Value::as_array)
                .filter(|a| (least..=12).contains(&a.len()))
                .ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        format!("armies must list {least}..12 names"),
                    )
                })?
                .iter()
                .map(|v| {
                    v.as_str()
                        .filter(|s| {
                            !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control)
                        })
                        .map(str::to_string)
                        .ok_or_else(|| Error::new("invalid_arguments", "Invalid army name"))
                })
                .collect::<Result<_>>()?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let retry = actions.receipt_exists(id);
            let mut units_route = inproc::route("units");
            let had_route = units_route.is_some();
            if let Some(group) = join {
                // existing armies into an existing group: by command only (the badge drag has no mouse path here)
                let Some(mut ch) = units_route else {
                    return Err(Error::new(
                        "inproc_refused",
                        format!(
                            "armies join an existing army group by command (in-process family units), which is not usable here{}",
                            inproc::os_unavailable().map(|r| format!(": {r}")).unwrap_or_default()
                        ),
                    ));
                };
                if names.contains(&group) {
                    return Err(Error::new(
                        "invalid_arguments",
                        "an army group cannot join itself",
                    ));
                }
                let action = json!({"kind":"army_group_join","armies":names,"group":group});
                let before = settle::Roster::from_view(&armies::armies(process)?);
                let mut settle = || {
                    let now = armies::armies(process)?;
                    let verdict = settle::group_join(
                        &before,
                        &settle::Roster::from_view(&now),
                        &names,
                        &group,
                    );
                    Ok(verdict.outcome(now))
                };
                let mut reply = None;
                let mut dispatch = || {
                    authority.authorize(token, &epoch)?;
                    let (armies_at, group_at) = ui::read(process, |r, i| {
                        let a = names
                            .iter()
                            .map(|n| armies::group_address(r, i, n))
                            .collect::<Result<Vec<_>>>()?;
                        Ok((a, armies::group_address(r, i, &group)?))
                    })?;
                    match inproc_units::to_army_group(&mut ch, &armies_at, group_at) {
                        inproc::Routed::Done(v) => {
                            reply = Some(v);
                            if crate::image::verdict_mode() == crate::image::VerdictMode::Defer {
                                crate::image::note_expect(membership_judge::expect_group(
                                    &before,
                                    &names,
                                    Some(&group),
                                ));
                            }
                            Ok(())
                        }
                        inproc::Routed::Refused(what) => Err(inproc::refused_error(&what)),
                        inproc::Routed::Gui => Err(Error::new(
                            "inproc_refused",
                            "the module did not post the assign into the army group",
                        )),
                    }
                };
                let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
                return Ok(with_inproc(receipt, reply));
            }
            if !retry && !had_route {
                self.keys.preflight()?;
            }
            let action = json!({"kind":"army_group_create","armies":names});
            let keys = &self.keys;
            let verified = std::cell::Cell::new(false);
            let before = settle::Roster::from_view(&armies::armies(process)?);
            let mut settle = || {
                let now = armies::armies(process)?;
                Ok(if verified.get() {
                    journal::Outcome::Reached(now)
                } else {
                    let verdict =
                        settle::group_create(&before, &settle::Roster::from_view(&now), &names);
                    verdict.outcome(now)
                })
            };
            let mut units_reply = None;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                // one ArmyGroup command over the armies (they share a theatre; the module checks it)
                units_reply = module_in_process(&mut units_route, |ch| {
                    let groups = ui::read(process, |r, i| {
                        names
                            .iter()
                            .map(|n| armies::group_address(r, i, n))
                            .collect::<Result<Vec<_>>>()
                    })?;
                    Ok(inproc_units::army_group_new(ch, &groups))
                })?;
                if units_reply.is_some() {
                    if crate::image::verdict_mode() == crate::image::VerdictMode::Defer {
                        crate::image::note_expect(membership_judge::expect_group(
                            &before, &names, None,
                        ));
                    }
                    return Ok(());
                }
                if had_route {
                    keys.preflight()?;
                }
                armies::create_group(process, keys, &names)?;
                verified.set(true);
                Ok(())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(with_inproc(receipt, units_reply));
        }
        if name == "hoi4_army_commander" {
            allowed(
                args,
                &["army", "general", "reassign", "request_id", "lease_token"],
            )?;
            let army = string(args, "army")?;
            let general = string(args, "general")?;
            let reassign = args
                .get("reassign")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            for v in [army, general] {
                if v.is_empty() || v.len() > 128 || v.chars().any(char::is_control) {
                    return Err(Error::new(
                        "invalid_arguments",
                        "Invalid army or general name",
                    ));
                }
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let retry = actions.receipt_exists(id);
            // a listed commander's surname, folded name or id names him (g92a: "Kesselring")
            let resolved = match commanders::canonical_name(process, general) {
                Ok(n) => n,
                Err(e) if matches!(e.code, "unknown_commander" | "ambiguous_commander") => {
                    return Err(e)
                }
                // an unreadable roster leaves the name to the commander list, as before
                Err(_) => general.to_string(),
            };
            let general = resolved.as_str();
            let mut units_route = inproc::route("units");
            let had_route = units_route.is_some();
            if !retry {
                if !had_route {
                    self.keys.preflight()?;
                }
                commanders::precheck(process, army, general, reassign)?;
            }
            let action = json!({"kind":"army_commander","army":army,"general":general});
            let keys = &self.keys;
            let mut settle = || {
                let now = ui::read(process, |r, i| armies::commander(r, i, army))?;
                let detail = json!({"army":army,"commander":now});
                // C12: the commander before is not kept here; a non-retry that is not the general reads as not
                // applied (the old rule), so `before` is the value read now
                Ok(readback::setting(
                    now.as_deref(),
                    general,
                    now.as_deref(),
                    retry,
                    detail,
                ))
            };
            let mut units_reply = None;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                // SetArmyLeader(the leader by name, the army or army group), one command
                units_reply = module_in_process(&mut units_route, |ch| {
                    let (g, l) = ui::read(process, |r, i| {
                        Ok((
                            armies::group_address(r, i, army)?,
                            units::leader_address(r, i, general)?,
                        ))
                    })?;
                    Ok(inproc_units::leader(ch, g, Some(l)))
                })?;
                if units_reply.is_some() {
                    return Ok(());
                }
                if had_route {
                    keys.preflight()?;
                }
                armies::assign_commander(process, keys, army, general)
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(with_inproc(receipt, units_reply));
        }
        if name == "hoi4_army_exercise" {
            allowed(
                args,
                &["armies", "on", "stop_at_max", "request_id", "lease_token"],
            )?;
            let names: Vec<String> = args
                .get("armies")
                .and_then(Value::as_array)
                .filter(|a| (1..=24).contains(&a.len()))
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .filter(|v: &Vec<String>| {
                    (1..=24).contains(&v.len())
                        && v.iter().all(|n| {
                            !n.is_empty() && n.len() <= 128 && !n.chars().any(char::is_control)
                        })
                })
                .ok_or_else(|| {
                    Error::new("invalid_arguments", "armies must be 1..24 army names")
                })?;
            let on = args
                .get("on")
                .and_then(Value::as_bool)
                .ok_or_else(|| Error::new("invalid_arguments", "on must be a boolean"))?;
            let at_max = on
                && match args.get("stop_at_max") {
                    None => true,
                    Some(v) => v.as_bool().ok_or_else(|| {
                        Error::new("invalid_arguments", "stop_at_max must be a boolean")
                    })?,
                };
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            // an army whose every division stands at the training maximum gains nothing from a start, and the game
            // takes the order without effect (stream run, 1937.02.17: Army 2, 13 of 13 divisions at the
            // maximum, posted by the module, the card unchanged, NotApplied, held 246 days): it is named, not posted
            let trained = if on {
                armies::armies_with(process, None)
                    .map(|read| armies::exercise::at_training_max(&read, &names))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            if !trained.is_empty() && trained.len() == names.len() && !actions.receipt_exists(id) {
                return Err(Error::new(
                    "at_training_max",
                    format!(
                        "Every division of {} stands at the training maximum (hoi4_armies experience.at_training_max): \
                         an exercise gains nothing; nothing was posted",
                        trained.join(", ")
                    ),
                ));
            }
            let names: Vec<String> = names.into_iter().filter(|n| !trained.contains(n)).collect();
            let cards = || -> Value {
                names
                    .iter()
                    .map(|a| {
                        let s = ui::read(process, |r, i| armies::exercise::state(r, i, a));
                        (
                            a.clone(),
                            s.map(|s| s.json())
                                .unwrap_or_else(|e| json!({"unreadable":e.code})),
                        )
                    })
                    .collect::<serde_json::Map<String, Value>>()
                    .into()
            };
            // armies started without the stop at the maximum (the game ignored the Shift variant)
            let plain: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
            let one = |cards: &Value, a: &str| -> bool {
                let c = &cards[a];
                let plain_ok =
                    on && c["exercising"] == json!(true) && plain.borrow().iter().any(|p| p == a);
                plain_ok
                    || c["exercising"].as_bool().is_some_and(|x| {
                        armies::exercise::reached(
                            armies::exercise::Shown {
                                exercising: x,
                                stop_at_max: c["stop_at_max"].as_bool().unwrap_or(false),
                            },
                            on,
                            at_max,
                        )
                    })
            };
            let reached =
                |cards: &Value| -> usize { names.iter().filter(|a| one(cards, a)).count() };
            let before = cards();
            let retry = actions.receipt_exists(id);
            // live 141 (S37): an army whose card already shows the asked state is not ordered again (the game's
            // check refuses a repeat, which read as a refusal under a Verified receipt): nothing_to_change when
            // every army is already there, and only the others are ordered otherwise
            let todo: Vec<String> = names.iter().filter(|a| !one(&before, a)).cloned().collect();
            if todo.is_empty() && !retry {
                return Err(Error::new(
                    "nothing_to_change",
                    "Every army named already shows the exercise state asked for; nothing was posted",
                ));
            }
            // the input preflight (notices, windows) runs only when an army goes to the mouse: an order the module
            // posts for every army needs no input at all (it held the input controller for a second before)
            let action =
                json!({"kind":"army_exercise","armies":names,"on":on,"stop_at_max":at_max});
            let refused: std::cell::RefCell<Vec<Value>> = std::cell::RefCell::new(Vec::new());
            // FILM-2: the module posts the order into the game's command
            // queue and the game runs it on its own thread later; the first read, 30-50 ms after
            // the post, often came before that (bu193fa/fb: 10 of 20 orders closed NotApplied on
            // it while the module had answered 'posted' for every army). A card that has not
            // reached the asked state is read again until armies::exercise::RUN_WAIT has passed
            // since the first read, and only then closes the receipt.
            let first_read: std::cell::Cell<Option<std::time::Instant>> =
                std::cell::Cell::new(None);
            let mut settle = || {
                let now = cards();
                let done = reached(&now);
                let first = first_read.get().unwrap_or_else(std::time::Instant::now);
                first_read.set(Some(first));
                let detail = json!({"before":before,"after":now,"refused":*refused.borrow(),
                    "stop_at_max_unavailable":*plain.borrow(),
                    "read_ms":first.elapsed().as_millis() as u64});
                let all_refused = !todo.is_empty() && refused.borrow().len() >= todo.len();
                Ok(
                    match armies::exercise::receipt(
                        done,
                        names.len(),
                        reached(&before),
                        retry,
                        all_refused,
                        first.elapsed(),
                    ) {
                        armies::exercise::Receipt::Reached => journal::Outcome::Reached(detail),
                        armies::exercise::Receipt::Diverged => journal::Outcome::Diverged(detail),
                        armies::exercise::Receipt::Unchanged => journal::Outcome::Unchanged(detail),
                        armies::exercise::Receipt::ReadAgain => journal::Outcome::Unknown,
                    },
                )
            };
            let keys = &self.keys;
            // the battle plan bar's own command per army through the module's exercise family (off in
            // auto until S37-EXERCISE); the mouse path serves the armies the module does not post for its own reasons
            let mut exercise_route = if retry {
                None
            } else {
                inproc::route("exercise")
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let mut last = None;
                let mut by_mouse: Vec<String> = todo.clone();
                if let Some(answered) = exercise_route
                    .as_mut()
                    .and_then(|ch| inproc_exercise::post(ch, process, &todo, on, at_max))
                {
                    by_mouse.retain(|a| !answered.iter().any(|(n, _)| n == a));
                    for (army, answer) in answered {
                        if let Err(e) = answer {
                            refused
                                .borrow_mut()
                                .push(json!({"army":army,"code":e.code,"message":e.message}));
                            last = Some(e);
                        }
                    }
                }
                if !by_mouse.is_empty() && !retry {
                    keys.preflight()?;
                }
                for army in &by_mouse {
                    match armies::exercise::set(process, keys, army, on, at_max) {
                        Ok(true) => plain.borrow_mut().push(army.clone()),
                        Ok(false) => {}
                        Err(e) => {
                            refused
                                .borrow_mut()
                                .push(json!({"army":army,"code":e.code,"message":e.message}));
                            last = Some(e);
                        }
                    }
                }
                match last {
                    Some(e) if refused.borrow().len() >= todo.len() => Err(e),
                    _ => Ok(()),
                }
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            let unchanged: Vec<&String> = names.iter().filter(|a| !todo.contains(a)).collect();
            return Ok(
                json!({"receipt":receipt,"already_as_asked":unchanged,"at_training_max":trained}),
            );
        }
        if name == "hoi4_paradrop" {
            // the paradrop tool's source and target clicks and the plan bar's execute, by the game's own
            // commands through the module (family orders2; off in auto until S21-PARADROP); no mouse path
            allowed(
                args,
                &[
                    "army",
                    "from_state",
                    "target_province",
                    "division_ids",
                    "execute",
                    "request_id",
                    "lease_token",
                ],
            )?;
            paradrop::allowed_mode(inproc::mode())?;
            let army = string(args, "army")?;
            if army.is_empty() || army.len() > 128 || army.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid army name"));
            }
            let from = args
                .get("from_state")
                .and_then(Value::as_i64)
                .filter(|v| (1..4096).contains(v))
                .ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "from_state must be a state id (1..4095)",
                    )
                })? as i32;
            let target = args
                .get("target_province")
                .and_then(Value::as_i64)
                .filter(|v| (1..100_000).contains(v))
                .ok_or_else(|| {
                    Error::new("invalid_arguments", "target_province must be a province id")
                })? as i32;
            let ids: Option<Vec<String>> = match args.get("division_ids") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_array()
                        .filter(|a| (1..=64).contains(&a.len()))
                        .and_then(|a| {
                            a.iter()
                                .map(|x| {
                                    x.as_str()
                                        .filter(|s| !s.is_empty() && s.len() <= 64)
                                        .map(String::from)
                                })
                                .collect::<Option<Vec<String>>>()
                        })
                        .ok_or_else(|| {
                            Error::new("invalid_arguments", "division_ids: 1..64 division ids")
                        })?,
                ),
            };
            let execute = args.get("execute").and_then(Value::as_bool).unwrap_or(true);
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let observed = guard.observe(process)?;
            let epoch = observed.epoch;
            authority.authorize(token, &epoch)?;
            let mut route = inproc::route("orders2");
            if route.is_none() {
                return Err(Error::new(
                    "in_process_unavailable",
                    "the in-process module's orders2 family is not serving: nothing was posted",
                ));
            }
            let (bases, _) = airact::own(process)?;
            let source = paradrop::source_province(&bases, from)?;
            // the pre-flight refuses, before any post, an order the game could never drop (too few idle
            // transports at the base, the drop out of their range); the rest (air, divisions, war) rides in the reply
            let preflight = landspec::gather(process, army, from, target)
                .map(|p| landspec::preflight(&p))
                .unwrap_or_else(|e| json!({"unavailable": e.message}));
            if let Some(code) = preflight["order_blocking"].get(0).and_then(Value::as_str) {
                return Err(Error::new(
                    if code == "air_base_unknown" {
                        "air_base_unknown"
                    } else {
                        "paradrop_preflight"
                    },
                    format!(
                        "paradrop pre-flight ({code}); nothing was posted: {}",
                        preflight["checks"]
                    ),
                ));
            }
            let group = ui::read(process, |r, i| armies::group_address(r, i, army))?;
            let in_group = ui::read(process, |r, i| armies::group_division_ptrs(r, i, group))?;
            let divisions = match &ids {
                Some(ids) => {
                    let ptrs = ui::read(process, |r, i| armies::division_ptrs(r, i, ids))?;
                    if let Some(k) = ptrs.iter().position(|p| !in_group.contains(p)) {
                        return Err(Error::new(
                            "invalid_arguments",
                            format!("division {} is not in {army}", ids[k]),
                        ));
                    }
                    ptrs
                }
                None => in_group,
            };
            let action = json!({"kind":"paradrop","army":army,"source_province":source,
                "target_province":target,"divisions":divisions.len(),"execute":execute});
            let order: std::cell::Cell<Option<i32>> = std::cell::Cell::new(None);
            let mut reply = Value::Null;
            let mut settle = || {
                let Some(o) = order.get() else {
                    return Ok(journal::Outcome::Unknown);
                };
                let tops: Vec<(i32, i32, bool)> =
                    ui::read(process, |r, i| armies::orders::group_orders(r, i, group))?
                        .into_iter()
                        .map(|(_, n)| (n.kind, n.id, n.executing))
                        .collect();
                let detail = json!({"army":army,"order_id":o,"orders":tops.len()});
                Ok(match paradrop::settled(&tops, o, execute) {
                    Some(true) => journal::Outcome::Reached(detail),
                    Some(false) => journal::Outcome::Diverged(detail),
                    None => journal::Outcome::Unchanged(detail),
                })
            };
            let kind4 = || -> Result<Vec<(i32, i32, bool)>> {
                Ok(
                    ui::read(process, |r, i| armies::orders::group_orders(r, i, group))?
                        .into_iter()
                        .map(|(_, n)| (n.kind, n.id, n.executing))
                        .collect(),
                )
            };
            let before: Vec<i32> = kind4()?
                .into_iter()
                .filter(|o| o.0 == 4)
                .map(|o| o.1)
                .collect();
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let ch = route
                    .as_mut()
                    .ok_or_else(|| Error::new("in_process_unavailable", "no channel"))?;
                // the source post runs on the game's queue: the new order is read from the army
                // for up to 3 s (S21-PARADROP t301p)
                let mut new_order = || -> Result<Option<i32>> {
                    for _ in 0..30 {
                        if let Some(o) = paradrop::new_paradrop(&before, &kind4()?) {
                            return Ok(Some(o));
                        }
                        crate::phase::sleep(std::time::Duration::from_millis(100));
                    }
                    Ok(None)
                };
                let (o, r) = paradrop::drop(
                    ch,
                    group,
                    source,
                    target,
                    &divisions,
                    execute,
                    &mut new_order,
                )?;
                order.set(Some(o));
                reply = r;
                Ok(())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt,"in_process":reply,"preflight":preflight}));
        }
        if name == "hoi4_army_fallback" || name == "hoi4_army_area_defense" {
            let fallback = name == "hoi4_army_fallback";
            if fallback {
                allowed(
                    args,
                    &["army", "states", "provinces", "request_id", "lease_token"],
                )?;
            } else {
                allowed(
                    args,
                    &["army", "states", "settings", "request_id", "lease_token"],
                )?;
                refuse_unbuilt_args(name, args)?;
            }
            let army = string(args, "army")?;
            if army.is_empty() || army.len() > 128 || army.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid army name"));
            }
            let states: Vec<i32> = args
                .get("states")
                .and_then(Value::as_array)
                .filter(|a| (1..=8).contains(&a.len()))
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_i64)
                        .filter(|v| (1..4096).contains(v))
                        .map(|v| v as i32)
                        .collect::<Vec<_>>()
                })
                .filter(|v: &Vec<i32>| (1..=8).contains(&v.len()))
                .ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "states must be 1..8 state ids (1..4095)",
                    )
                })?;
            // the exact fallback line (provinces in drawing order) through the module's orders2 family
            // when it is usable; `states` stays the mouse path's line (it ignores the province list)
            let line: Option<Vec<i32>> = match args.get("provinces") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_array()
                        .filter(|a| (1..=1024).contains(&a.len()))
                        .and_then(|a| {
                            a.iter()
                                .map(|x| {
                                    x.as_i64()
                                        .filter(|p| (1..100_000).contains(p))
                                        .map(|p| p as i32)
                                })
                                .collect::<Option<Vec<i32>>>()
                        })
                        .ok_or_else(|| {
                            Error::new(
                                "invalid_arguments",
                                "provinces: 1..1024 province ids in drawing order",
                            )
                        })?,
                ),
            };
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let observed = guard.observe(process)?;
            let epoch = observed.epoch;
            authority.authorize(token, &epoch)?;
            let game_dir = mapdata::game_dir(&epoch.game.exe)?;
            let nodes = || ui::read(process, |r, i| armies::plan_nodes(r, i, army));
            let before = nodes()?;
            let retry = actions.receipt_exists(id);
            // the game takes battle-plan orders only from an army led by a general: without one the area
            // tool's clicks select states and place nothing (s6v: Army 1 without a general
            // input_readback_failed on [68]; with Rommel the same order Verified at once)
            if !retry {
                let view = armies::armies(process)?;
                let leaderless = view["armies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|a| a["army"].as_str() == Some(army))
                    .is_some_and(|a| a["commander"].is_null());
                if leaderless {
                    return Err(Error::new(
                        "no_commander",
                        format!(
                            "{army} has no commander: the game takes battle-plan orders only from an army led by a \
                             general (hoi4_army_commander first); nothing was clicked"
                        ),
                    ));
                }
            }
            let mut inproc_route = if fallback && !retry {
                inproc::route("orders2")
            } else {
                line.as_ref().and_then(|_| inproc::route("orders2"))
            };
            // without a province list the line is the one the mouse stroke would draw over the states, as provinces
            // in drawing order, for the game's own fallback command; a line that cannot be made from the map, or
            // that touches a province the player does not control, leaves the mouse path
            let line = match (line, inproc_route.is_some()) {
                (None, true) => {
                    let made = armies::fallback_line_from_states(process, &game_dir, army, &states);
                    let own = made.as_ref().and_then(|l| {
                        front_plan::foreign_province(process, &game_dir, l)
                            .ok()
                            .map(|bad| bad.is_none())
                    });
                    match (made, own) {
                        (Some(l), Some(true)) => Some(l),
                        _ => {
                            inproc_route = None;
                            None
                        }
                    }
                }
                (l, _) => l,
            };
            if line.is_none() {
                inproc_route = None;
            }
            // an area-defence order through the module (family `holds`): one map click per state, the
            // first makes the order, the rest go into its id
            let mut area_existing: Option<(i32, Vec<i32>)> = None;
            let mut holds_route = if fallback || retry {
                None
            } else {
                inproc::route("holds")
            };
            if holds_route.is_some() {
                // the map tool takes battle-plan orders only from an army led by a general; a state the player does
                // not control is not a click the tool takes (refused before anything is posted)
                let view = armies::armies(process)?;
                let leaderless = view["armies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|a| a["army"].as_str() == Some(army))
                    .is_some_and(|a| a["commander"].is_null());
                if leaderless {
                    return Err(Error::new(
                        "no_commander",
                        format!(
                            "{army} has no commander: the game takes battle-plan orders only from an army led by a \
                             general (hoi4_army_commander first); nothing was posted"
                        ),
                    ));
                }
                let controlled = armies::controlled_state_ids(process)?;
                if let Some(bad) = states.iter().find(|s| !controlled.contains(s)) {
                    return Err(Error::new(
                        "invalid_arguments",
                        format!("state {bad} is not controlled by the player: an area order covers own states"),
                    ));
                }
                // ONE AREA ORDER PER ARMY: a new order replaces the army's old one in the game (s81b:
                // Army 2's order over 55 was dropped when [64,58] made a new one). The states go into the army's
                // standing area order by its id; those already in it are not clicked (a click removes a state)
                area_existing = inproc_holds::standing_area(&view, army);
                if let Some((_, held)) = &area_existing {
                    if states.iter().all(|s| held.contains(s)) {
                        return Err(Error::new(
                            "nothing_to_change",
                            format!("{army}'s area order already holds {states:?}"),
                        ));
                    }
                }
            }
            if !retry && inproc_route.is_none() && holds_route.is_none() {
                self.keys.preflight()?;
            }
            let mut inproc_reply = Value::Null;
            // review 1210 S1-2: the in-process post's instant (an unchanged plan right after it is not yet a verdict)
            let ip_posted: std::cell::Cell<Option<std::time::Instant>> = std::cell::Cell::new(None);
            let kind = if fallback {
                "army_fallback"
            } else {
                "army_area_defense"
            };
            let action = json!({"kind":kind,"army":army,"states":states});
            let keys = &self.keys;
            let mut settle = || {
                let now = nodes()?;
                let detail = json!({"army":army,"plan_orders":now});
                // an area order is proven by its states: the army's area order holds every state asked for
                // (adding to a standing order does not change the order count)
                if !fallback {
                    let view = armies::armies(process)?;
                    if let Some((_, held)) = inproc_holds::standing_area(&view, army) {
                        if states.iter().all(|s| held.contains(s)) {
                            return Ok(journal::Outcome::Reached(
                                json!({"army":army,"area_states":held}),
                            ));
                        }
                    }
                }
                if retry {
                    // the tool's own baseline is gone: only the area's states above settle it
                    return Ok(journal::Outcome::Unknown);
                }
                plan_judge::note(
                    json!({"kind": plan_judge::KIND, "tool": kind, "army": army, "fallback": fallback,
                        "states": states, "before": before}),
                );
                Ok(settle::after_post(
                    ip_posted.get(),
                    settle::order_growth(before, now).outcome(detail),
                ))
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if let (Some(ch), Some(line)) = (inproc_route.as_mut(), line.as_ref()) {
                    if let Some(bad) = front_plan::foreign_province(process, &game_dir, line)? {
                        return Err(Error::new(
                            "invalid_arguments",
                            format!("province {bad} is not in a state the player controls"),
                        ));
                    }
                    let group = ui::read(process, |r, i| armies::group_address(r, i, army))?;
                    let req =
                        inproc_orders::request2("orders2.fallback", group, &[], line, &[], None)?;
                    let reply = ch.orders_post(req)?;
                    if inproc::game_refused(&reply) {
                        return Err(inproc::refused_error("fallback line"));
                    }
                    if !inproc::all_posted(&reply) {
                        return Err(Error::new(
                            "inproc_refused",
                            format!(
                                "the module did not post the fallback line: {}",
                                reply["reason"]
                                    .as_str()
                                    .or(reply["error"].as_str())
                                    .unwrap_or("?")
                            ),
                        ));
                    }
                    inproc_reply = reply;
                    ip_posted.set(Some(std::time::Instant::now()));
                    return Ok(());
                }
                if let Some(ch) = holds_route.as_mut() {
                    let group = ui::read(process, |r, i| armies::group_address(r, i, army))?;
                    let routed = match &area_existing {
                        Some((oid, held)) => {
                            let add: Vec<i32> = states
                                .iter()
                                .copied()
                                .filter(|s| !held.contains(s))
                                .collect();
                            inproc_holds::area_into(ch, group, *oid, &add)
                        }
                        None => inproc_holds::area(ch, group, &states),
                    };
                    match routed {
                        inproc::Routed::Done(v) => {
                            inproc_reply = v;
                            ip_posted.set(Some(std::time::Instant::now()));
                            return Ok(());
                        }
                        inproc::Routed::Refused(what) => return Err(inproc::refused_error(&what)),
                        inproc::Routed::Gui => keys.preflight()?,
                    }
                }
                if fallback {
                    armies::fallback(process, keys, &game_dir, army, &states)
                } else {
                    armies::area_defense(process, keys, &game_dir, army, &states)
                }
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(if inproc_reply.is_null() {
                json!({"receipt":receipt})
            } else {
                json!({"receipt":receipt,"in_process":inproc_reply})
            });
        }
        if name == "hoi4_army_offensive" {
            allowed(
                args,
                &[
                    "army",
                    "state_id",
                    "province_id",
                    "states",
                    "spearhead",
                    "target_provinces",
                    "parent_order",
                    "replace_order",
                    "root",
                    "request_id",
                    "lease_token",
                ],
            )?;
            // the exact target line (provinces in drawing order) through the module: a spearhead under
            // parent_order (orders2.spearhead), or a new path for an existing offensive's target line (replace_order,
            // orders.set_path). A new plain offensive has no in-process command yet: the stroke below draws it.
            let target: Option<Vec<i32>> = match args.get("target_provinces") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_array()
                        .filter(|a| (1..=1024).contains(&a.len()))
                        .and_then(|a| {
                            a.iter()
                                .map(|x| {
                                    x.as_i64()
                                        .filter(|p| (1..100_000).contains(p))
                                        .map(|p| p as i32)
                                })
                                .collect::<Option<Vec<i32>>>()
                        })
                        .ok_or_else(|| {
                            Error::new(
                                "invalid_arguments",
                                "target_provinces: 1..1024 province ids in drawing order",
                            )
                        })?,
                ),
            };
            let order_arg = |k: &str| -> Result<Option<i32>> {
                match args.get(k) {
                    None | Some(Value::Null) => Ok(None),
                    Some(v) => v
                        .as_i64()
                        .filter(|v| (1..=100_000_000).contains(v))
                        .map(|v| Some(v as i32))
                        .ok_or_else(|| {
                            Error::new("invalid_arguments", format!("{k}: an order id"))
                        }),
                }
            };
            let parent_order = order_arg("parent_order")?;
            let replace_order = order_arg("replace_order")?;
            // an army group's offensive from one named root front (default: from every root holding divisions)
            let root_arg = order_arg("root")?;
            if root_arg.is_some() && (parent_order.is_some() || replace_order.is_some()) {
                return Err(Error::new(
                    "invalid_arguments",
                    "root names an army group's root front; give it without parent_order or replace_order",
                ));
            }
            if (parent_order.is_some() || replace_order.is_some()) && target.is_none() {
                return Err(Error::new(
                    "invalid_arguments",
                    "parent_order and replace_order need target_provinces",
                ));
            }
            if parent_order.is_some() && replace_order.is_some() {
                return Err(Error::new(
                    "invalid_arguments",
                    "give parent_order or replace_order, not both",
                ));
            }
            // The game's spearhead order (battle-plan bar) instead of an offensive line.
            let spearhead = match args.get("spearhead") {
                None => false,
                Some(v) => v.as_bool().ok_or_else(|| {
                    Error::new("invalid_arguments", "spearhead must be true or false")
                })?,
            };
            // A deep line across several states side by side (2..12 state ids).
            let across: Option<Vec<i32>> = match args.get("states") {
                None => None,
                Some(v) => Some(
                    v.as_array()
                        .filter(|a| (2..=12).contains(&a.len()))
                        .and_then(|a| {
                            a.iter()
                                .map(|x| {
                                    x.as_i64()
                                        .filter(|v| (1..4096).contains(v))
                                        .map(|v| v as i32)
                                })
                                .collect::<Option<Vec<i32>>>()
                        })
                        .ok_or_else(|| {
                            Error::new(
                                "invalid_arguments",
                                "states must be 2..12 state ids (1..4095)",
                            )
                        })?,
                ),
            };
            if across.is_some() && args.get("province_id").is_some() {
                return Err(Error::new(
                    "invalid_arguments",
                    "states draws one line across the states; it takes no province_id",
                ));
            }
            // The objective inside the state: the line is drawn through its depth.
            let through =
                match args.get("province_id") {
                    None => None,
                    Some(v) => Some(v.as_i64().filter(|v| (1..30000).contains(v)).ok_or_else(
                        || Error::new("invalid_arguments", "province_id must be 1..29999"),
                    )? as i32),
                };
            let army = string(args, "army")?;
            if army.is_empty() || army.len() > 128 || army.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid army name"));
            }
            let state = args
                .get("state_id")
                .and_then(Value::as_i64)
                .filter(|v| (1..4096).contains(v))
                .ok_or_else(|| Error::new("invalid_arguments", "state_id must be 1..4095"))?
                as i32;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let observed = guard.observe(process)?;
            let epoch = observed.epoch;
            authority.authorize(token, &epoch)?;
            // live F39 (w19a): an army group's offensive was posted and never executed (NotApplied x4): refused
            // before input, naming the armies an offensive goes to
            let plan_of = |name: &str| {
                ui::read(process, |r, i| {
                    armies::orders::of_named(r, i, name, &Default::default())
                })
                .map(Value::from)
                .unwrap_or(Value::Null)
            };
            // round 24 (w25g probe step 3): under a split-0 group front the game's NewFront attaches the group's
            // offensive itself (48 divisions); posted in process and verified by that child, else refused as before
            let mut group_post = false;
            if let Ok(Some(list)) = ui::read(process, |r, i| armies::group_armies(r, i, army)) {
                let splits = ui::read(process, |r, i| {
                    let g = armies::group_address(r, i, army)?;
                    armies::orders::front_splits(r, i, g)
                })
                .unwrap_or_default();
                let why = armies::group_offensive_refusal_why(&splits);
                let fronts: Vec<(String, Vec<i64>)> = list
                    .into_iter()
                    .map(|a| {
                        let f = armies::front_ids(&plan_of(&a));
                        (a, f)
                    })
                    .collect();
                let names: Vec<String> = fronts
                    .iter()
                    .filter(|f| f.1.is_empty())
                    .map(|f| f.0.clone())
                    .collect();
                match why {
                    None => group_post = true,
                    Some(why) => {
                        let states = army_front_states(process, &names);
                        return Err(armies::army_group_refusal(
                            army,
                            why,
                            &armies::front_ids(&plan_of(army)),
                            &fronts,
                            &states,
                        ));
                    }
                }
            }
            let game_dir = mapdata::game_dir(&epoch.game.exe)?;
            let nodes = || ui::read(process, |r, i| armies::plan_nodes(r, i, army));
            let before = nodes()?;
            let read_plan = || {
                ui::read(process, |r, i| {
                    armies::orders::of_named(r, i, army, &Default::default())
                })
                .map(Value::from)
                .unwrap_or(Value::Null)
            };
            let plan_before = read_plan();
            // live F47 (w21a): an army whose front is its army group's has none of its own: no offensive attaches
            if plan_before.is_array()
                && armies::front_ids(&plan_before).is_empty()
                && replace_order.is_none()
                && parent_order.is_none()
                && !actions.receipt_exists(id)
            {
                return Err(armies::no_front_refusal(army));
            }
            // live probe 13+ (probe-a2): with state_id alone the stroke through the state's middle was taken by
            // the game toward state 85 (Diverged); with a province of the state (A3: the arrow's target 6332, the
            // victory point of 763) it was Verified and the state retaken. The tool picks the objective itself.
            // live F23 (w14a/t1_offensive.json): the objective 6332 (the victory point) was chosen, but the
            // click stroke at its depth was still taken to 85; A3's stroke at 281 (near the front) reached 763. A
            // plain offensive now goes in process whenever family orders serves (any backend): the game's own
            // NewFront with the objective as its target line, never a stroke; the stroke is the fallback and then
            // aims at the state's province nearest the front
            let line_route =
                (target.is_none() && across.is_none() && !spearhead && replace_order.is_none())
                    .then(|| inproc::route("orders"))
                    .flatten();
            let chosen = if through.is_none() && across.is_none() && target.is_none() {
                let vps = mapdata::state_victory_points(&game_dir).ok();
                let provs = mapdata::state_provinces(&game_dir, state).unwrap_or_default();
                // the objective is a province still to take: the game's NewFront makes nothing toward a target its
                // front already stands on (an ended offensive's objective re-sent: 24 posts, none made anything)
                let held = held_by_player(process, &provs);
                let (vps_free, provs) = objective_candidates(
                    vps.as_ref().and_then(|v| v.get(&state)).map(Vec::as_slice),
                    &provs,
                    held.as_ref(),
                );
                if provs.is_empty() && held.as_ref().is_some_and(|h| !h.is_empty()) {
                    return Err(Error::new(
                        "objective_held",
                        format!("every province of state {state} is already controlled by us: name a state still to take; nothing was sent"),
                    )
                    .with_data(json!({"state_id": state, "army": army})));
                }
                let pos = mapdata::positions(&game_dir).ok();
                let front: Vec<(f64, f64)> = plan_line_ids(&plan_before)
                    .iter()
                    .filter_map(|p| pos.as_ref().and_then(|m| m.get(p).copied()))
                    .collect();
                default_objective(
                    line_route.is_none(),
                    vps_free.as_deref(),
                    &provs,
                    &front,
                    |p| pos.as_ref().and_then(|m| m.get(&p).copied()),
                )
            } else {
                None
            };
            let through = through.or(chosen);
            // a line across states side by side goes in process too: the game's NewFront with a connected target line
            // through each state's objective in the order given (the war bed's offensives came with `states` and,
            // having no route, were refused in every batch and drawn by mouse at 3.4-6.5 s each)
            let across_line: Option<Vec<i32>> = across
                .as_ref()
                .filter(|_| {
                    across_by_command(
                        target.is_some(),
                        spearhead,
                        replace_order.is_some(),
                        inproc::route("orders").is_some(),
                    )
                })
                .and_then(|states| {
                    let vps = mapdata::state_victory_points(&game_dir).ok();
                    let pos = mapdata::positions(&game_dir).ok();
                    let front: Vec<(f64, f64)> = plan_line_ids(&plan_before)
                        .iter()
                        .filter_map(|p| pos.as_ref().and_then(|m| m.get(p).copied()))
                        .collect();
                    let mut inside = std::collections::BTreeSet::new();
                    let mut stops = Vec::new();
                    for s in states {
                        let provs = mapdata::state_provinces(&game_dir, *s).ok()?;
                        inside.extend(provs.iter().copied());
                        stops.push(default_objective(
                            false,
                            vps.as_ref().and_then(|v| v.get(s)).map(Vec::as_slice),
                            &provs,
                            &front,
                            |p| pos.as_ref().and_then(|m| m.get(&p).copied()),
                        )?);
                    }
                    let nb = reach::neighbours(&game_dir).ok()?;
                    reach::line_through(&stops, &inside, &nb)
                        .filter(|l| (1..=1024).contains(&l.len()))
                });
            let line_route =
                line_route.or_else(|| across_line.as_ref().and_then(|_| inproc::route("orders")));
            let by_line = line_route.is_some() && (through.is_some() || across_line.is_some());
            // the group's offensive is proven only as the module's NewFront under its root (w19a's four NotApplied
            // were the click stroke across states 97/10/90/88: no child came); one objective only
            if group_post && (!by_line || across.is_some()) && !actions.receipt_exists(id) {
                return Err(Error::new(
                    "army_group_not_army",
                    format!(
                        "{army} is an army group: its offensive goes only in process under its split-0 front (one \
                         objective, no states list, spearhead or replace_order); nothing was sent"
                    ),
                )
                .with_data(json!({"army_group": army, "why": "group_offensive_needs_in_process",
                    "alternative": [{"tool": "hoi4_army_offensive", "army": army, "state_id": state}]})));
            }
            let target = if across_line.is_some() {
                across_line
            } else if by_line {
                through.map(|p| vec![p])
            } else {
                target
            };
            // the states the new arrow must reach: the line's states, or the one target state
            let want: Vec<i32> = across.clone().unwrap_or_else(|| vec![state]);
            // an army group's offensive goes from EVERY root front of the group that holds divisions (or the named
            // `root`): a group front along a border is split by the game into several roots, and one offensive under
            // one root left the others executing a bare front that never attacks. A root whose offensive toward these
            // states already holds divisions is answered already_attached and not sent again.
            let group_roots: Option<armies::GroupRoots> = if group_post
                && replace_order.is_none()
                && parent_order.is_none()
                && by_line
            {
                let all = armies::group_roots(&plan_before);
                let roots: Vec<i64> = match root_arg {
                    Some(r) if all.iter().any(|(id, _)| *id == i64::from(r)) => vec![i64::from(r)],
                    Some(r) => {
                        return Err(Error::new(
                            "invalid_arguments",
                            format!(
                                "root {r} is not a root front of {army} holding divisions (roots with divisions: {:?})",
                                all.iter().map(|(id, _)| *id).collect::<Vec<_>>()
                            ),
                        ))
                    }
                    None => all.iter().map(|(id, _)| *id).collect(),
                };
                let standing: Vec<(i64, Value)> = roots
                    .iter()
                    .filter_map(|r| armies::root_standing(&plan_before, *r, &want).map(|s| (*r, s)))
                    .collect();
                let to_post: Vec<i64> = roots
                    .into_iter()
                    .filter(|r| !standing.iter().any(|(s, _)| s == r))
                    .collect();
                (!to_post.is_empty() || !standing.is_empty()).then_some((to_post, standing))
            } else {
                if root_arg.is_some() {
                    return Err(Error::new(
                        "invalid_arguments",
                        format!("root names a root front of an army group's own plan drawn by command; {army} is not one here (for an army give parent_order with target_provinces)"),
                    ));
                }
                None
            };
            // what each root's front line touches, read before the post: a root the game makes nothing under is
            // answered with it (contact), so its cause is read, not guessed
            let root_contacts: BTreeMap<i64, Value> = match &group_roots {
                Some((to_post, _)) if !to_post.is_empty() => {
                    let nb = reach::neighbours(&game_dir).ok();
                    let near = |p: i32| -> Vec<i32> {
                        nb.as_ref()
                            .and_then(|g| g.get(&p).cloned())
                            .unwrap_or_default()
                    };
                    let mut asked: Vec<i32> = to_post
                        .iter()
                        .flat_map(|r| armies::root_line(&plan_before, *r))
                        .flat_map(&near)
                        .collect();
                    asked.sort_unstable();
                    asked.dedup();
                    let read = ui::read(process, |r, i| {
                        let player = crate::game::context_from_reader(r, i)?.player;
                        Ok((player, states::province_controllers(r, i, &asked)?))
                    })
                    .ok();
                    match read {
                        Some((player, ctl)) => {
                            let ctl: BTreeMap<i32, String> = ctl.into_iter().collect();
                            to_post
                                .iter()
                                .map(|r| {
                                    (
                                        *r,
                                        armies::root_contact(
                                            &plan_before,
                                            *r,
                                            &near,
                                            &|p| ctl.get(&p).cloned(),
                                            &player,
                                        ),
                                    )
                                })
                                .collect()
                        }
                        None => BTreeMap::new(),
                    }
                }
                _ => BTreeMap::new(),
            };
            if let Some((to_post, standing)) = &group_roots {
                if to_post.is_empty() && !actions.receipt_exists(id) {
                    let roots = armies::root_verdicts(&plan_before, &plan_before, &[], standing);
                    return Ok(
                        json!({"result": "already_attached", "standing": standing[0].1, "roots": roots,
                        "army": army, "plan": plan_before,
                        "reason": "every root front of this army group already has an offensive toward these states holding divisions: nothing was sent"}),
                    );
                }
            }
            // an army group's offensive toward these states already attached (with divisions) is answered as it stands,
            // read back, never sent again (a re-send stood queued or failed on the channel)
            if group_post && replace_order.is_none() && group_roots.is_none() {
                if let Some(standing) = armies::group_offensive_standing(&plan_before, &want) {
                    return Ok(
                        json!({"result": "already_attached", "standing": standing, "army": army,
                        "plan": plan_before, "reason": "an offensive of this army group toward these states already holds divisions: nothing was sent"}),
                    );
                }
            }
            let retry = actions.receipt_exists(id);
            // a plain new offensive is orders.new_front (family orders): COrderNewFrontCommand makes the
            // arrow and its target line under the parent front, exactly as the X stroke does (s89a: the same tree)
            let family = if replace_order.is_some() || !spearhead {
                "orders"
            } else {
                "orders2"
            };
            let mut inproc_route = if by_line {
                line_route
            } else {
                target.as_ref().and_then(|_| inproc::route(family))
            };
            if !retry && inproc_route.is_none() {
                self.keys.preflight()?;
            }
            // live F25 (w15e/f.out): a front by state left Armee Nord two front parts (67 on 5, 68 on 188)
            // and the offensive was refused plan_parent_unknown: the tool chooses the front whose line lies
            // nearest the objective
            let parent_chosen = match (&inproc_route, parent_order, replace_order, target.as_ref())
            {
                (Some(_), None, None, Some(line)) if group_roots.is_none() => {
                    let pos = mapdata::positions(&game_dir).ok();
                    let land = land_distances(process, &game_dir, line);
                    nearest_front(
                        &plan_before,
                        line,
                        |p| pos.as_ref().and_then(|m| m.get(&p).copied()),
                        land.as_ref(),
                    )
                }
                _ => None,
            };
            let parent_order = parent_order.or(parent_chosen);
            let mut inproc_reply = Value::Null;
            // per root of a group offensive: the module's reply or the refusal (code, reason)
            let root_posts: std::cell::RefCell<Vec<armies::RootPost>> =
                std::cell::RefCell::new(Vec::new());
            let action = offensive_action(&OffensiveAction {
                army,
                state,
                parent_chosen,
                through,
                chosen,
                by_line,
                across: across.as_deref(),
                spearhead,
            });
            let keys = &self.keys;
            // review 1210 S1-2: the in-process post's instant (an unchanged plan right after it is not yet a verdict)
            let ip_posted: std::cell::Cell<Option<std::time::Instant>> = std::cell::Cell::new(None);
            // what the verdict needs from before the post, noted in the Posted receipt so a later look judges it from
            // fresh reads without the tool (and without its baseline re-taken after the order)
            let offensive_expect = || {
                let posts: Vec<Value> = root_posts
                    .borrow()
                    .iter()
                    .map(|(r, p)| match p {
                        Ok(v) => json!([r, {"ok": v}]),
                        Err((c, m)) => json!([r, {"err": [c, m]}]),
                    })
                    .collect();
                json!({"kind": plan_judge::KIND, "tool": "army_offensive", "army": army, "before": before,
                    "plan_before": plan_before, "want": want, "spearhead": spearhead,
                    "replace_order": replace_order.filter(|_| target.is_some()), "group_post": group_post,
                    "standing": group_roots.as_ref().map(|(_, s)| s.clone()), "root_posts": posts,
                    "root_contacts": root_contacts})
            };
            let settle_read = || {
                let now = nodes()?;
                // the plan read back from the game: the new line's target states and width
                let plan = read_plan();
                let expect = offensive_expect();
                let out = offensive_verdict(&expect, now, &plan, retry);
                if !retry {
                    plan_judge::note(expect);
                }
                Ok(out)
            };
            let mut settle = || settle_read().map(|o| settle::after_post(ip_posted.get(), o));
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if let (Some(ch), Some(line), Some((to_post, _))) =
                    (inproc_route.as_mut(), target.as_ref(), group_roots.as_ref())
                {
                    // one NewFront under each root; a root the module or the game refuses is named, the others go on
                    let mut replies = Vec::new();
                    let mut first_err = None;
                    for root in to_post {
                        if let Some((code, reason)) =
                            armies::root_objective_on_front(&plan_before, *root, line)
                        {
                            replies.push(json!({"root": root, "code": code, "reason": reason}));
                            root_posts
                                .borrow_mut()
                                .push((*root, Err((code.clone(), reason.clone()))));
                            first_err.get_or_insert(Error::new(
                                "objective_on_front",
                                format!("root {root}: {reason}; nothing was sent"),
                            ));
                            continue;
                        }
                        let r = offensive_in_process(
                            process,
                            ch,
                            army,
                            line,
                            Some(*root as i32),
                            None,
                            spearhead,
                        );
                        match r {
                            Ok(v) => {
                                replies.push(json!({"root": root, "reply": v}));
                                root_posts.borrow_mut().push((*root, Ok(v)));
                            }
                            Err(e) => {
                                replies.push(
                                    json!({"root": root, "code": e.code, "reason": e.message}),
                                );
                                root_posts.borrow_mut().push((
                                    *root,
                                    Err((e.code.to_string(), e.message.to_string())),
                                ));
                                first_err.get_or_insert(e);
                            }
                        }
                    }
                    if root_posts.borrow().iter().all(|(_, r)| r.is_err()) {
                        if let Some(e) = first_err {
                            return Err(e);
                        }
                    }
                    inproc_reply = json!({"roots": replies});
                    ip_posted.set(Some(std::time::Instant::now()));
                    return Ok(());
                }
                if let (Some(ch), Some(line)) = (inproc_route.as_mut(), target.as_ref()) {
                    inproc_reply = offensive_in_process(
                        process,
                        ch,
                        army,
                        line,
                        parent_order,
                        replace_order,
                        spearhead,
                    )?;
                    ip_posted.set(Some(std::time::Instant::now()));
                    return Ok(());
                }
                match &across {
                    Some(st) => {
                        armies::offensive_across(process, keys, &game_dir, army, st, spearhead)
                    }
                    None => {
                        armies::offensive(process, keys, &game_dir, army, state, through, spearhead)
                    }
                }
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(if inproc_reply.is_null() {
                json!({"receipt":receipt})
            } else {
                json!({"receipt":receipt,"in_process":inproc_reply})
            });
        }
        if name == "hoi4_army_move" {
            return self.order_army_move(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority: &*authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_army_plan" {
            return self.order_army_plan(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority: &*authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_army_front" {
            allowed(
                args,
                &[
                    "army",
                    "state_id",
                    "from_state",
                    "from_states",
                    "provinces",
                    "against",
                    "own_states",
                    "host",
                    "parent_order",
                    "replace_order",
                    "narrow",
                    "divisions",
                    "split_by_army",
                    "request_id",
                    "lease_token",
                ],
            )?;
            let army = string(args, "army")?;
            // divisions names the army's divisions the front is for (1..48 ids as hoi4_armies
            // lists them); the rest keep their standing orders
            let only_ids: Option<Vec<String>> = match args.get("divisions") {
                None => None,
                Some(v) => Some(
                    v.as_array()
                        .filter(|a| !a.is_empty() && a.len() <= 48)
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(str::to_string))
                                .collect::<Vec<_>>()
                        })
                        .filter(|ids| !ids.is_empty())
                        .ok_or_else(|| {
                            Error::new(
                                "invalid_arguments",
                                "divisions must be 1..48 division ids (as hoi4_armies lists them)",
                            )
                        })?,
                ),
            };
            if only_ids.is_some()
                && (args.get("narrow").is_some() || args.get("replace_order").is_some())
            {
                return Err(Error::new(
                    "invalid_arguments",
                    "divisions draws a new front for those divisions: no narrow or replace_order",
                ));
            }
            // live probe 13+ (probe-b): narrow:true asks for the contact of own_states only: the drag along
            // those own states (as from_states), never the game's whole theatre section
            let narrow = args.get("narrow").and_then(Value::as_bool).unwrap_or(false);
            let stated = if narrow { None } else { front_stated(args)? };
            if army.is_empty() || army.len() > 128 || army.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid army name"));
            }
            // live probe 13+ (probe-b): against + own_states needs no state_id (the in-process front along that contact)
            let state = front_state_arg(args.get("state_id"), stated.is_some())?;
            let one =
                match args.get("from_state") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(v.as_i64().filter(|v| (1..4096).contains(v)).ok_or_else(
                        || Error::new("invalid_arguments", "from_state must be 1..4095"),
                    )? as i32),
                };
            let many = armies::segment_states(args.get("from_states"))?;
            let listed = many.clone();
            let segment: Option<Vec<i32>> = match (one, many) {
                (Some(_), Some(_)) => {
                    return Err(Error::new(
                        "invalid_arguments",
                        "give from_state or from_states, not both",
                    ))
                }
                (Some(s), None) => Some(vec![s]),
                (None, many) => many,
            };
            let segment = if narrow {
                Some(narrow_segment(args)?)
            } else {
                segment
            };
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            // live F10: settled by the top order ids (a front can take the place of an area defence)
            let orders = || ui::read(process, |r, i| armies::top_order_ids(r, i, army));
            let before = orders()?;
            let retry = actions.receipt_exists(id);
            // round 24 (w25g): a group front takes the armies' own orders; what it replaced is said per army
            let group_plans = || -> Option<Vec<(String, Value)>> {
                let list = ui::read(process, |r, i| armies::group_armies(r, i, army)).ok()??;
                Some(
                    list.into_iter()
                        .map(|a| {
                            let p = ui::read(process, |r, i| {
                                armies::orders::of_named(r, i, &a, &Default::default())
                            })
                            .map(Value::from)
                            .unwrap_or(Value::Null);
                            (a, p)
                        })
                        .collect(),
                )
            };
            let plans_before = group_plans();
            // a front stated by provinces goes through the module's orders family when it is usable
            // (never under auto before its live pass); otherwise the drag below, which ignores the province list
            // bridge c9 slice 3: a front by state alone goes in process too when the plan-root family is usable: the
            // stated line is the own border facing that state (the highlighted line the front tool offers there),
            // bound to the game's own front sections as with `against`; the drag stays the fallback
            // live F36 (w18): Armee Nord's fronts stood on state 5, with no land route to the exclave 763: a
            // front asked on a state the army cannot walk to is refused before any input, with where it can stand
            if let (Some(st), None, false) = (state, stated.as_ref(), retry) {
                if let Some(e) = front_reach_refusal(process, army, st) {
                    return Err(e);
                }
            }
            // 02:22: a front asked on state X stands on the border with X only, or says how much
            // wider it is: the asked span is X and the own states bordering it
            let border_asked: Option<Vec<i32>> = match (state, stated.as_ref(), segment.as_ref()) {
                (Some(st), None, None) if !retry => front_border_states(process, st),
                _ => None,
            };
            let mut stated = stated;
            let mut by_state = false;
            let inproc_route = match stated {
                Some(_) => inproc::route("orders"),
                None if retry => None,
                None if narrow => None,
                None => inproc::route_unproven("orders")
                    .filter(|ch| inproc::family_usable(&ch.hello, "orders2", inproc::mode()))
                    .and_then(|ch| {
                        let st = front_by_state(process, state?, segment.as_deref())?;
                        stated = Some(st);
                        by_state = true;
                        Some(ch)
                    }),
            };
            // the named divisions: the army's own, as the module posts them, with the orders that hold them now
            let mut only_ptrs: Option<Vec<u64>> = None;
            let plan_ids = || {
                ui::read(process, |r, i| {
                    armies::orders::of_named(r, i, army, &Default::default())
                })
                .map(Value::from)
                .unwrap_or(Value::Null)
            };
            let partial_before = only_ids.as_ref().map(|_| plan_ids());
            if let (Some(ids), false) = (only_ids.as_ref(), retry) {
                if inproc_route.is_none() || stated.is_none() {
                    return Err(Error::new(
                        "front_divisions_need_in_process",
                        "a front for named divisions goes only in process (family orders2, a state_id or a stated \
                         line); nothing was sent",
                    ));
                }
                let mine = ui::read(process, |r, i| armies::army_division_ids(r, i, army))?;
                let foreign: Vec<&String> = ids.iter().filter(|d| !mine.contains(d)).collect();
                if !foreign.is_empty() {
                    return Err(Error::new(
                        "divisions_not_in_army",
                        format!("{foreign:?} are not divisions of {army}; nothing was sent"),
                    )
                    .with_data(json!({"army": army, "not_in_army": foreign})));
                }
                only_ptrs = Some(ui::read(process, |r, i| armies::division_ptrs(r, i, ids))?);
            }
            if !retry && inproc_route.is_none() {
                self.keys.preflight()?;
            }
            let action = json!({"kind":"army_front","army":army,"state_id":state,"from_state":one});
            let mut action = action;
            if let Some(list) = &listed {
                action["from_states"] = json!(list);
            }
            if by_state {
                action["by_state"] = json!(true);
            }
            if narrow {
                action["narrow"] = json!(true);
            }
            if let Some(ids) = &only_ids {
                action["divisions"] = json!(ids);
            }
            let keys = &self.keys;
            // a stated line the game's sections did not hold whole is reported, never Verified
            let cut: std::cell::RefCell<Option<Value>> = std::cell::RefCell::new(None);
            // the coverage goes in the receipt itself too (o96a: read in the receipt, not found)
            let covered: std::cell::RefCell<Option<Value>> = std::cell::RefCell::new(None);
            // review 1210 S1-2: the in-process post's instant (an unchanged plan right after it is not yet a verdict)
            let ip_posted: std::cell::Cell<Option<std::time::Instant>> = std::cell::Cell::new(None);
            let front_expect = || {
                json!({"kind": plan_judge::KIND, "tool": "army_front", "army": army, "before": before,
                    "coverage": covered.borrow().clone(), "only_ids": only_ids, "partial_before": partial_before,
                    "cut": cut.borrow().clone(), "asked": segment.as_ref().or(border_asked.as_ref())})
            };
            let settle_read = || {
                let now = orders()?;
                let expect = front_expect();
                let plan = plan_ids();
                let line = front_set_path(&expect)
                    .map(|(order, _)| {
                        ui::read(process, |r, i| {
                            let g = armies::group_address(r, i, army)?;
                            armies::orders::group_orders(r, i, g)
                        })
                        .map(|nodes| inproc_orders::order_line(&nodes, order))
                    })
                    .transpose()?
                    .flatten();
                let out = front_verdict(&expect, &now, &plan, line.as_deref());
                if retry {
                    // the tool's own baseline was taken after the order: only a reached target settles it
                    return Ok(match out {
                        reached @ journal::Outcome::Reached(_)
                            if front_set_path(&expect).is_none() =>
                        {
                            reached
                        }
                        _ => journal::Outcome::Unknown,
                    });
                }
                plan_judge::note(expect);
                Ok(out)
            };
            let mut settle = || settle_read().map(|o| settle::after_post(ip_posted.get(), o));
            let mut inproc_route = inproc_route;
            let mut inproc_reply = Value::Null;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if let (Some(ch), Some(st)) = (inproc_route.as_mut(), stated.as_ref()) {
                    // set before the call: an error after the module posted still leaves a root coming
                    ip_posted.set(Some(std::time::Instant::now()));
                    inproc_reply = front_in_process(process, ch, army, st, only_ptrs.as_deref())?;
                    let c = &inproc_reply["coverage"];
                    *covered.borrow_mut() = Some(c.clone());
                    if c["uncovered"].as_array().is_some_and(|a| !a.is_empty()) {
                        *cut.borrow_mut() = Some(c.clone());
                    }
                    return Ok(());
                }
                let Some(state) = state else {
                    return Err(Error::new(
                        "capability_unavailable",
                        "against + own_states without state_id goes only in process (family orders); give state_id for the drag",
                    ));
                };
                armies::front(process, keys, army, state, segment.as_deref())
                    .map_err(|e| narrow_refusal(narrow, state, segment.as_deref(), e))
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            let mut out = if inproc_reply.is_null() {
                json!({"receipt":receipt})
            } else {
                json!({"receipt":receipt,"in_process":inproc_reply})
            };
            if let (Some(was), Some(is)) = (plans_before.as_ref(), group_plans()) {
                out["replaced"] = armies::front_replaced(was, &is);
            }
            return Ok(out);
        }
        if name == "hoi4_army_create" {
            return self.order_army_create(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority: &*authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_army_assign" {
            return self.order_army_assign(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority: &*authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_train" {
            return self.order_train(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority: &*authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_deploy_locations" {
            allowed(args, &["state_id", "request_id", "lease_token"])?;
            let state = args
                .get("state_id")
                .and_then(Value::as_i64)
                .filter(|v| (1..4096).contains(v))
                .ok_or_else(|| Error::new("invalid_arguments", "state_id must be 1..4095"))?
                as i32;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let retry = actions.receipt_exists(id);
            // in process (family `training`): the location command for every queue without one, the
            // state's first own province as the click; the queues' own province field is the read-back (no panel)
            let mut locate_route = if retry {
                None
            } else {
                inproc::route("training")
            };
            let locate_province = match locate_route {
                Some(_) => mapdata::game_dir(&epoch.game.exe)
                    .and_then(|d| mapdata::state_provinces(&d, state))
                    .ok()
                    .and_then(|p| p.first().copied()),
                None => None,
            };
            if locate_province.is_none() {
                locate_route = None;
            }
            let in_memory = locate_route.is_some();
            let unlocated = || {
                if in_memory {
                    inproc_training::unlocated(process)
                } else {
                    ui::read(process, deployment::unlocated)
                }
            };
            let start = unlocated()?;
            if !retry && !in_memory {
                self.keys.preflight()?;
            }
            let action = json!({"kind":"deploy_locations","state_id":state});
            let keys = &self.keys;
            let mut settle = || {
                let now = unlocated()?;
                let detail = json!({"lines_without_location":now});
                Ok(if retry && now != 0 {
                    journal::Outcome::Diverged(detail)
                } else {
                    settle::locations(start, now).outcome(detail)
                })
            };
            let mut locate_reply = None;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if let Some(p) = locate_province {
                    locate_reply = inproc_training::locate(process, &mut locate_route, p)?;
                    if locate_reply.is_some() {
                        return Ok(());
                    }
                    keys.preflight()?;
                }
                deployment::set_locations(process, keys, state).map(|_| ())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(with_inproc(receipt, locate_reply));
        }
        if name == "hoi4_decisions_list" {
            allowed(args, &["lease_token", "facts", "source"])?;
            let token = string(args, "lease_token")?;
            if args.get("source").and_then(Value::as_str) == Some("compare") {
                let epoch = guard.observe(process)?.epoch;
                authority.authorize(token, &epoch)?;
                let module = inproc_decisions::listed(process)?;
                self.keys.preflight()?;
                let panel = json!({"decisions": decisions::list(process, &self.keys)?});
                let compare = inproc_decisions::compare_with_panel(&module, &panel);
                return Ok(json!({"compare": compare, "module": module, "panel": panel}));
            }
            let panel_only = match args.get("source").and_then(Value::as_str) {
                None | Some("auto") => false,
                Some("panel") => true,
                Some(other) => {
                    return Err(Error::new(
                        "invalid_argument",
                        format!("source: auto, panel or compare, not {other}"),
                    ))
                }
            };
            // what can make each named decision takeable, from the game's scripts
            let wanted: Vec<String> = match args.get("facts") {
                None => Vec::new(),
                Some(Value::Array(keys)) if keys.len() <= 64 => keys
                    .iter()
                    .map(|k| {
                        k.as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 128)
                            .map(str::to_string)
                            .ok_or_else(|| Error::new("invalid_argument", "facts: decision keys"))
                    })
                    .collect::<Result<_>>()?,
                Some(_) => {
                    return Err(Error::new(
                        "invalid_argument",
                        "facts: an array of at most 64 decision keys",
                    ))
                }
            };
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            // the module's read first (no window, no input); the panel only when the module did not read
            let module = if panel_only {
                Err(Error::new(
                    "not_asked",
                    "source panel: the panel listing was asked",
                ))
            } else {
                inproc_decisions::listed(process)
            };
            let mut out = match module {
                Ok(v) => v,
                Err(module_err) => {
                    self.keys.preflight()?;
                    json!({"decisions":decisions::list(process, &self.keys)?,"source":"panel",
                        "module":module_err.to_string()})
                }
            };
            if !wanted.is_empty() {
                if let Ok(dir) = mgmt::game_dir(process) {
                    out["facts"] = crate::decision_facts::facts(&dir, &wanted);
                }
            }
            return Ok(out);
        }
        if name == "hoi4_decision_take" {
            return self.order_decision_take(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_politics_options" || name == "hoi4_politics_choose" {
            let choosing = name == "hoi4_politics_choose";
            if choosing {
                allowed(
                    args,
                    &["category", "slot", "idea", "request_id", "lease_token"],
                )?;
            } else {
                allowed(
                    args,
                    &["category", "slot", "slots_only", "ideas", "lease_token"],
                )?;
            }
            let category = politics_category(args)?;
            let index = args
                .get("slot")
                .and_then(Value::as_u64)
                .filter(|v| *v <= 7)
                .ok_or_else(|| Error::new("invalid_arguments", POLITICS_SLOT_HELP))?
                as usize;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let before = politics::current(process, category, index)?;
            if !choosing && args.get("slots_only") == Some(&json!(true)) {
                // the holders only, from memory: no window is opened (the executor
                // decides from them whether a seat's window is worth opening at all)
                let slots = politics::slots(process, category)?;
                let mut out = json!({"category":category,"slot":index,"current":before,"slots":slots,"slots_only":true});
                // named ideas priced from the game's scripts, still without a window
                if let Some(ideas) = args.get("ideas").and_then(Value::as_array) {
                    let ideas: Vec<String> = ideas
                        .iter()
                        .filter_map(|i| i.as_str().map(str::to_string))
                        .collect();
                    out["options"] = json!(politics::priced(process, &ideas));
                }
                return Ok(out);
            }
            if !choosing {
                self.keys.preflight()?;
                let slots = politics::slots(process, category)?;
                let options = politics::list(process, &self.keys, category, index)?;
                return Ok(
                    json!({"category":category,"slot":index,"current":before,"options":options,"slots":slots}),
                );
            }
            let idea = string(args, "idea")?;
            if idea.is_empty()
                || idea.len() > 128
                || !idea
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(Error::new("invalid_arguments", "Invalid idea key"));
            }
            let id = string(args, "request_id")?;
            let retry = actions.receipt_exists(id);
            // in process (family `politics`): a law (an idea of the game's idea database) by the politics
            // view's own command, the objects from the game's lists (the idea database, the own active ideas), no panel;
            // a key that is no idea (an advisor, staff: characters) goes to the mouse path
            let mut law_route = if retry {
                None
            } else {
                inproc::route("politics")
            };
            let law = match law_route {
                Some(_) => ui::read(process, |r, i| inproc_politics::law(r, i, idea))?,
                None => None,
            };
            if law.is_none() {
                law_route = None;
            }
            let law_before = law
                .as_ref()
                .and_then(|l| l.current.as_ref().map(|c| c.1.clone()));
            if !retry && law.is_none() {
                if before.as_deref() == Some(idea)
                    || politics::holder(process, category, idea)?.is_some()
                {
                    return Err(Error::new(
                        "invalid_target",
                        "The slot already holds this idea (or another slot of the category does)",
                    ));
                }
                self.keys.preflight()?;
            }
            let in_process = law.is_some();
            let action =
                json!({"kind":"politics_choose","category":category,"slot":index,"idea":idea});
            let keys = &self.keys;
            // a law posted in process takes effect on the game's next frame: a read 90 ms later still
            // showed the old law (s81b: limited_exports and service_by_requirement read
            // back NotApplied, PP spent and both active a moment later). Unchanged counts only after
            // IPC_SETTLE, as for production.
            let ipc_posted: std::cell::Cell<Option<std::time::Instant>> =
                std::cell::Cell::new(None);
            let mut settle = || {
                if in_process {
                    // the own active ideas: the law active = Reached; the replaced one still active = Unchanged
                    let own = ui::read(process, inproc_politics::active)?;
                    let keys_now: Vec<&str> = own.iter().map(|(_, k)| k.as_str()).collect();
                    let early = ipc_posted
                        .get()
                        .is_some_and(|t| t.elapsed() < inproc::IPC_SETTLE);
                    return Ok(readback::politics_law(
                        &keys_now,
                        idea,
                        law_before.as_deref(),
                        early,
                    ));
                }
                let now = politics::current(process, category, index)?;
                let held = politics::holder(process, category, idea)?;
                Ok(readback::politics_slot(
                    json!(now),
                    json!(held),
                    &json!(before),
                ))
            };
            let mut law_reply = None;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if let Some(l) = law.as_ref() {
                    law_reply =
                        module_in_process(&mut law_route, |ch| Ok(inproc_politics::take(ch, l)))?;
                    if law_reply.is_some() {
                        ipc_posted.set(Some(std::time::Instant::now()));
                        return Ok(());
                    }
                    keys.preflight()?;
                }
                politics::choose(process, keys, category, index, idea)
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(with_inproc(receipt, law_reply));
        }
        if name == "hoi4_construction_add" {
            return self.order_construction_add(
                process,
                name,
                args,
                order_lane::Ctl {
                    guard,
                    authority,
                    actions,
                    lane: false,
                },
            );
        }
        if name == "hoi4_focus_start" && args.contains_key("continuous") {
            // the continuous focus through the module's cfocus family (no mouse path;
            // HOI4_BACKEND=inprocess until S34-CFOCUS passes)
            return inproc_cfocus::act(args, process, guard, authority, actions);
        }
        if name == "hoi4_focus_start" {
            allowed(args, &["focus", "request_id", "lease_token"])?;
            let key = string(args, "focus")?;
            if key.is_empty()
                || key.len() > 128
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(Error::new("invalid_arguments", "Invalid focus key"));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let expected = guard.observe_context(process)?;
            let epoch = guard.epoch.clone();
            let lease_end = authority.authorize(token, &epoch)?;
            let fence = action_fence::Fence {
                process,
                epoch: &epoch,
                expected: &expected,
                authority,
                token,
                // Fixed up front, never extended later. The budget covers what the action is
                // built to do: a cold tree needs ~3 s before the pan stage and the pan loop may
                // take its full twelve drags at about 1.2 s each (live: 12 s expired at the tenth
                // drag of a node that was still coming closer, so far nodes could never start).
                until: (Instant::now() + focus::START_BUDGET).min(lease_end),
                stop: None,
            };
            let check_input = || fence.input_check();
            let bounded_keys = self.keys.guarded(&fence, &check_input)?;
            let process: &(dyn Process + Send + Sync) = &fence;
            let action = json!({"kind":"focus_start","focus":key});
            let mut picks_route = inproc::route("picks");
            let had_route = picks_route.is_some();
            if !actions.receipt_exists(id) {
                focus::check(&focus::progress(process)?, key)?;
                if !had_route {
                    bounded_keys.preflight()?;
                }
            }
            let keys = &bounded_keys;
            // a focus posted in process starts on the game's next frame: an empty slot read right after the
            // post is no answer yet (g129a: three starts read back NotApplied 3 ms after the post and ran from
            // that day). Unchanged counts only after IPC_SETTLE, as for politics and production.
            let ipc_posted: std::cell::Cell<Option<std::time::Instant>> =
                std::cell::Cell::new(None);
            let mut settle = || {
                let now = focus::progress(process)?;
                let detail = json!({"active":now.active});
                let early = ipc_posted
                    .get()
                    .is_some_and(|t| t.elapsed() < inproc::IPC_SETTLE);
                Ok(settle::focus_posted(
                    now.active.as_deref(),
                    now.completed().contains(key),
                    key,
                    early,
                )
                .outcome(detail))
            };
            let mut picks_reply = None;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                // SetNationalFocus(own tag, the focus) after the game's own "can start", one command
                picks_reply = module_in_process(&mut picks_route, |ch| {
                    let f = crate::own_focus::focus_address(process, key)?;
                    Ok(inproc_picks::focus(ch, f))
                })?;
                if picks_reply.is_some() {
                    ipc_posted.set(Some(std::time::Instant::now()));
                    return Ok(());
                }
                if had_route {
                    keys.preflight()?;
                }
                focus::start(process, keys, key, fence.until)
            };
            let receipt =
                actions.execute_with(id, &epoch, action, &mut settle, &mut dispatch, true)?;
            return Ok(with_inproc(receipt, picks_reply));
        }
        let (id, token, steps) = clock_request(args)?;
        crate::pause_guard::note_clock_write(&id, clock_pause_target(&steps));
        let epoch = guard.epoch.clone();
        // the module's channel is probed before anything is journaled: when it serves every target, the write
        // takes no key preflight, no window and no key (tens of ms), inside a batch as alone
        let module = module_clock_channel(&steps);
        let mut backend = ClockWriter::new(
            ClockBackend {
                process,
                keys: &self.keys,
                guard,
                authority,
                token,
            },
            module,
        );
        // Both targets in one call (players write {"paused":false,"speed":3}): the speed goes
        // first under `<id>-speed`, then the pause state under the id itself.
        let mut receipts = Vec::new();
        let mut route = "none";
        for (step_id, action) in steps {
            let r = lock_journal(journal)?.execute(
                &step_id,
                &epoch,
                action,
                &mut backend,
                Duration::from_secs(10),
            )?;
            receipts.push(
                serde_json::to_value(r).map_err(|e| Error::new("journal_failed", e.to_string()))?,
            );
            if backend.route != "none" {
                route = backend.route;
            }
        }
        Ok(clock_answer(receipts, route))
    }
}

/// The new offensive arrows of a plan read back after a draw (ids absent `before`) when none of
/// them reaches a wanted state: the arrow's target states (a spearhead's path as well). None
/// when no new arrow stands or one reaches the line.
/// The target line of offensive `id` in a plan read (`armies::orders::of_named`): its province count, ends and
/// states; None when no front holds that offensive. Pure.
/// Whether an offensive's read-back target (`replaced_target`) holds every asked state.
fn path_reaches(target: Option<&Value>, want: &[i32]) -> bool {
    target.is_some_and(|t| {
        want.iter().all(|s| {
            t["states"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x.as_i64() == Some(i64::from(*s))))
        })
    })
}

fn replaced_target(plan: &Value, id: i32) -> Option<Value> {
    plan.as_array()
        .into_iter()
        .flatten()
        .flat_map(|front| front["offensives"].as_array().cloned().unwrap_or_default())
        .find(|o| o["id"].as_i64() == Some(i64::from(id)))
        .map(|o| o["target"].clone())
}

/// An offensive's verdict from its noted expectation (plan_judge::KIND, taken before the post) and the army's plan
/// read now: the same rule for the post's own read and for a later look. `retry` = a look through the tool at an
/// order whose own baseline is gone (only a reached target settles it there).
fn offensive_verdict(e: &Value, now: usize, plan: &Value, retry: bool) -> journal::Outcome {
    let before = e["before"]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);
    let plan_before = &e["plan_before"];
    let ints = |v: &Value| -> Vec<i64> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect()
    };
    let want: Vec<i32> = ints(&e["want"])
        .into_iter()
        .filter_map(|v| i32::try_from(v).ok())
        .collect();
    let spearhead = e["spearhead"].as_bool() == Some(true);
    let miss = offensive_miss(plan_before, plan, &want, spearhead);
    let mut detail = json!({"army": e["army"], "plan_orders": now, "plan": plan});
    if let Some(m) = &miss {
        detail["missed"] = m.clone();
    }
    // a new path keeps the order (no order grows): verified by the same id standing with a target line
    // that changed (o96a: the path took, id 100 with its 11 new provinces, and NotApplied was said because no order
    // was added)
    if let Some(rid) = e["replace_order"]
        .as_i64()
        .and_then(|v| i32::try_from(v).ok())
    {
        let (was, is) = (
            replaced_target(plan_before, rid),
            replaced_target(plan, rid),
        );
        detail["replaced"] = json!({"order": rid, "before": was.clone(), "after": is.clone()});
        // a changed path that does not reach the asked state is no new path (p129b: Army 7's and
        // Army 9's arrows were given the line 97 by command, each answered Verified, read back short of 97)
        let reaches = path_reaches(is.as_ref(), &want);
        if !reaches {
            detail["short"] = json!(true);
        }
        return match (&was, &is) {
            _ if retry => journal::Outcome::Unknown,
            (_, None) => journal::Outcome::Diverged(detail),
            // the game takes the path on a later frame: looked at again
            (Some(a), Some(b)) if a == b => journal::Outcome::Unknown,
            _ if !reaches => journal::Outcome::Diverged(detail),
            _ => journal::Outcome::Reached(detail),
        };
    }
    if let Some(standing) = e["standing"].as_array() {
        let standing: Vec<(i64, Value)> = standing
            .iter()
            .filter_map(|p| Some((p[0].as_i64()?, p[1].clone())))
            .collect();
        let posts: Vec<armies::RootPost> = e["root_posts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| {
                let root = p[0].as_i64()?;
                Some(match p[1].get("ok") {
                    Some(v) => (root, Ok(v.clone())),
                    None => {
                        let err = &p[1]["err"];
                        let s = |i: usize| err[i].as_str().unwrap_or("").to_string();
                        (root, Err((s(0), s(1))))
                    }
                })
            })
            .collect();
        let contacts: BTreeMap<i64, Value> = e["root_contacts"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.parse().ok()?, v.clone())))
            .collect();
        let mut roots = armies::root_verdicts(plan_before, plan, &posts, &standing);
        armies::with_contact(&mut roots, &contacts);
        let attached = roots
            .iter()
            .filter(|r| r["verdict"] == json!("attached"))
            .count();
        detail["roots"] = json!(roots);
        detail["roots_attached"] = json!(attached);
        detail["group_attached"] = armies::group_attached(plan_before, plan).unwrap_or(Value::Null);
        return if attached > 0 {
            journal::Outcome::Reached(detail)
        } else if retry {
            journal::Outcome::Unknown
        } else if now > before {
            journal::Outcome::Diverged(detail)
        } else {
            settle::order_growth(before, now).outcome(detail)
        };
    }
    if e["group_post"] == json!(true) {
        let attached = armies::group_attached(plan_before, plan);
        detail["group_attached"] = attached.clone().unwrap_or(Value::Null);
        return match attached {
            Some(_) => journal::Outcome::Reached(detail),
            None if retry => journal::Outcome::Unknown,
            // an arrow without divisions is no attached offensive
            None if now > before => journal::Outcome::Diverged(detail),
            None => settle::order_growth(before, now).outcome(detail),
        };
    }
    if retry {
        // the tool's baseline was taken after the order: only an arrow toward the asked states settles it
        return if miss.is_none() && path_reaches_any(plan, &want) {
            journal::Outcome::Reached(detail)
        } else {
            journal::Outcome::Unknown
        };
    }
    if miss.is_some() && now > before {
        // an arrow was drawn but the game took it elsewhere (s55a: four strokes into state 34 read back over 18 and
        // 980 and were each called done, so the same stroke went out again and five arrows stood on one front)
        journal::Outcome::Diverged(detail)
    } else {
        settle::order_growth(before, now).outcome(detail)
    }
}

/// Whether any offensive of the plan has a target line over every asked state.
fn path_reaches_any(plan: &Value, want: &[i32]) -> bool {
    plan.as_array()
        .into_iter()
        .flatten()
        .flat_map(|front| front["offensives"].as_array().cloned().unwrap_or_default())
        .any(|o| path_reaches(Some(&o["target"]), want))
}

fn offensive_miss(before: &Value, now: &Value, want: &[i32], spearhead: bool) -> Option<Value> {
    let arrows = |plan: &Value| -> Vec<Value> {
        plan.as_array()
            .into_iter()
            .flatten()
            .flat_map(|front| front["offensives"].as_array().cloned().unwrap_or_default())
            .collect()
    };
    let old: std::collections::HashSet<i64> = arrows(before)
        .iter()
        .filter_map(|o| o["id"].as_i64())
        .collect();
    let new: Vec<Value> = arrows(now)
        .into_iter()
        .filter(|o| o["id"].as_i64().is_some_and(|id| !old.contains(&id)))
        .collect();
    if new.is_empty() {
        return None;
    }
    let states = |v: &Value| -> Vec<i32> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_i64().map(|n| n as i32))
            .collect()
    };
    let reach = |o: &Value| -> Vec<i32> {
        let mut r = states(&o["target"]["states"]);
        if spearhead {
            r.extend(states(&o["path_states"]));
        }
        r
    };
    if new
        .iter()
        .any(|o| reach(o).iter().any(|s| want.contains(s)))
    {
        return None;
    }
    Some(json!({
        "wanted_states": want,
        "arrows": new
            .iter()
            .map(|o| json!({"id": o["id"], "target_states": o["target"]["states"]}))
            .collect::<Vec<_>>(),
        "why": "the game drew the line to other states (the wanted ones are not reachable from this front as drawn)"
    }))
}

#[cfg(test)]
mod card_not_shown_tests {
    /// S1936: 'war execute Legion Condor' was refused "Army card not shown" seven
    /// times; that refusal (and only it) sends the execute by command instead.
    #[test]
    fn the_bar_s_card_refusal_is_the_one_that_goes_by_command() {
        let card = crate::error::Error::new("gui_target_unavailable", "Army card not shown");
        assert!(super::card_not_shown(&card));
        let other =
            crate::error::Error::new("gui_target_unavailable", "Battle plan button not shown");
        assert!(!super::card_not_shown(&other));
        let code = crate::error::Error::new("action_unconfirmed", "Army card not shown");
        assert!(!super::card_not_shown(&code));
    }
}

#[cfg(test)]
mod panel_sweep_tests {
    /// hoi4_ui_act opened countrydecisionview, the act's own diff and verify saw
    /// it, and the sweep after the call closed it ("[closed] after hoi4_ui_act"), so every read
    /// that followed found it shut. Opening a window is the generic route's purpose: its acts
    /// (and the skills built of them) keep what they open; the agent closes it by the route.
    #[test]
    fn a_window_the_generic_route_opens_stays_open() {
        assert!(!super::sweeps_panels("hoi4_ui_act"));
        assert!(!super::sweeps_panels("hoi4_skill_run"));
        assert!(!super::sweeps_panels("hoi4_time"));
        assert!(super::sweeps_panels("hoi4_build"));
    }
}

#[cfg(test)]
mod air_wing_reason_tests {
    use super::*;

    fn snap(planes: i32, mask: i32, region: i32) -> airact::WingSnap {
        airact::WingSnap {
            name: "JG 1".into(),
            planes,
            base_id: 1,
            base_state: Some(64),
            transfer_base_id: 0,
            mission_mask: mask,
            region_id: region,
        }
    }

    #[test]
    fn every_wing_left_off_the_mission_has_a_reason() {
        let none = Value::Null;
        assert_eq!(
            air_wing_reason("JG 1", None, 1, Some(38), &none, &none)["code"],
            "wing_missing"
        );
        let failed = json!({"failed": [{"wing": "JG 1", "step": "region", "code": "refused_by_game_check"}]});
        let r = air_wing_reason("JG 1", Some(&snap(100, 1, 0)), 1, Some(38), &failed, &none);
        assert_eq!(r["code"], "refused_by_game_check");
        assert_eq!(r["step"], "region");
        let reach = json!({"out_of_range": ["JG 1"], "wings": [{"wing": "JG 1", "coverage": 0.0}]});
        let r = air_wing_reason("JG 1", Some(&snap(100, 1, 0)), 1, Some(38), &none, &reach);
        assert_eq!(r["code"], "out_of_range");
        assert_eq!(r["reach"]["coverage"], 0.0);
        assert_eq!(
            air_wing_reason("JG 1", Some(&snap(0, 1, 0)), 1, Some(38), &none, &none)["code"],
            "no_planes"
        );
        let r = air_wing_reason("JG 1", Some(&snap(100, 1, 0)), 1, Some(38), &none, &none);
        assert_eq!(r["code"], "region_not_taken");
        assert_eq!(
            air_wing_reason("JG 1", Some(&snap(100, 0, 0)), 1, Some(38), &none, &none)["code"],
            "mission_not_taken"
        );
    }
}

#[cfg(test)]
mod offensive_miss_tests {
    use super::*;

    fn plan(arrows: &[(i64, &[i64])]) -> Value {
        json!([{"kind": "front", "offensives": arrows
            .iter()
            .map(|(id, t)| json!({"id": id, "target": {"states": t}, "path_states": [42, 8]}))
            .collect::<Vec<_>>()}])
    }

    #[test]
    fn an_arrow_drawn_to_other_states_is_a_miss() {
        // s55a: a stroke into 34 read back over 18 (the front at 42-8)
        let before = plan(&[(115, &[18])]);
        let now = plan(&[(115, &[18]), (121, &[18]), (123, &[980])]);
        let m = offensive_miss(&before, &now, &[34], false).expect("a miss");
        assert_eq!(m["arrows"].as_array().unwrap().len(), 2);
        assert!(offensive_miss(&before, &now, &[34, 980], false).is_none());
        // no new arrow: nothing to judge
        assert!(offensive_miss(&now, &now, &[34], false).is_none());
        // a spearhead reaches through its path
        assert!(offensive_miss(&before, &now, &[8], true).is_none());
    }

    #[test]
    fn a_new_path_is_read_on_the_same_order() {
        // o96a: the path took on order 100 and no order was added
        let before = plan(&[(100, &[6, 34])]);
        let now = plan(&[(100, &[8, 6, 977, 34, 980])]);
        let (a, b) = (replaced_target(&before, 100), replaced_target(&now, 100));
        assert!(a.is_some() && b.is_some() && a != b);
        assert_eq!(replaced_target(&now, 101), None);
    }
}

#[cfg(test)]
mod argument_tests {
    use super::*;
    fn args(v: Value) -> serde_json::Map<String, Value> {
        v.as_object().unwrap().clone()
    }
    #[test]
    fn politics_categories_take_the_words_players_used_and_name_the_right_place() {
        assert_eq!(
            politics_category(&args(json!({"category": "government"}))).unwrap(),
            "government"
        );
        assert_eq!(
            politics_category(&args(json!({"category": "advisor"}))).unwrap(),
            "government"
        );
        assert_eq!(
            politics_category(&args(json!({"category": "High Command"}))).unwrap(),
            "military_staff"
        );
        let e = politics_category(&args(json!({"category": "officer_corps"}))).unwrap_err();
        assert!(e.message.contains("hoi4_officer_corps"), "{}", e.message);
        let e = politics_category(&args(json!({}))).unwrap_err();
        assert!(e.message.contains("research_production"), "{}", e.message);
        assert!(POLITICS_SLOT_HELP.contains("political advisors"));
    }
}

#[cfg(test)]
mod repath_receipt_tests {
    use super::*;
    #[test]
    fn a_new_path_reads_as_taken_only_where_it_reaches_the_asked_state() {
        // p129b: a path asked into 97 read back as [807, 98]
        let plan = json!([{"kind": "front", "offensives": [
            {"id": 9, "target": {"states": [807, 98], "provinces": 4}}]}]);
        let short = replaced_target(&plan, 9);
        assert!(!path_reaches(short.as_ref(), &[97]));
        assert!(path_reaches(short.as_ref(), &[98]));
        assert!(!path_reaches(None, &[97]));
        assert!(!path_reaches(replaced_target(&plan, 10).as_ref(), &[98]));
    }
}

#[cfg(test)]
mod navigation_config_tests {
    use super::*;
    #[test]
    fn find_navigation_permission_is_explicit_and_disabled_by_default() {
        let minimal: Config =
            serde_json::from_value(json!({"controller":"fixture","player":"GER"})).unwrap();
        assert!(!minimal.construction_navigation);
        let enabled: Config = serde_json::from_value(
            json!({"controller":"fixture","player":"GER","construction_navigation":true}),
        )
        .unwrap();
        assert!(enabled.construction_navigation);
        assert!(serde_json::from_value::<Config>(
            json!({"controller":"fixture","player":"GER","construction_navigation":1})
        )
        .is_err());
    }
}

#[cfg(test)]
mod placement_deadline_tests {
    use super::*;
    #[test]
    fn generic_bound_accepts_later_epochs_but_rejects_invalid_wall_clocks() {
        let original = 4_000_000_000.;
        assert_eq!(
            qualification_remaining(true, Some(original), original - 180.).unwrap(),
            Some(Duration::from_secs(180))
        );
        assert!(qualification_remaining(true, Some(original), original - 181.).is_err());
        for wall in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(qualification_remaining(true, Some(original), wall).is_err());
        }
    }

    #[test]
    fn fixed_grant_bound_is_required_and_never_grows_with_a_later_bind() {
        let original = 1000.;
        assert_eq!(
            qualification_remaining(true, Some(original), original - 120.).unwrap(),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            qualification_remaining(true, Some(original), original - 1.).unwrap(),
            Some(Duration::from_secs(1))
        );
        for end in [
            None,
            Some(original - 1.),
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(original + 181.),
        ] {
            assert!(qualification_remaining(true, end, original).is_err());
        }
        assert!(qualification_remaining(true, Some(original), original).is_err());
        assert_eq!(
            qualification_remaining(false, None, original).unwrap(),
            None
        );
    }
}

/// A `design` argument: a positive design id, or a design's name as hoi4_designs lists it
/// (case-insensitive, exact), resolved from the own design list in memory.
fn design_arg(process: &dyn Process, value: &Value) -> Result<i32> {
    if let Some(id) = value
        .as_i64()
        .and_then(|d| i32::try_from(d).ok())
        .filter(|d| *d > 0)
    {
        return Ok(id);
    }
    let name = value
        .as_str()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "design must be a design id or a design name from hoi4_designs",
            )
        })?;
    let all = designs::read_all(process)?;
    let found: Vec<i32> = all
        .iter()
        .filter(|d| d.variant.name.eq_ignore_ascii_case(name))
        .map(|d| d.variant.id)
        .collect();
    match found.as_slice() {
        [id] => Ok(*id),
        [] => Err(Error::new(
            "design_unknown",
            format!("No own design is named {name:?} (hoi4_designs lists the names and ids)"),
        )),
        _ => Err(Error::new(
            "design_ambiguous",
            format!("Several own designs are named {name:?}: pass the design id ({found:?})"),
        )),
    }
}

/// `HOI4_SPEED_LOCK` (internal speed 0..4): any other requested speed is refused.
fn speed_lock(lock: Option<&str>, want: i64) -> Result<()> {
    match lock.and_then(|l| l.trim().parse::<i64>().ok()) {
        Some(locked) if locked != want => Err(Error::new(
            "speed_locked",
            format!("This run holds the game at internal speed {locked} (HOI4_SPEED_LOCK); speed {want} is refused. Keep playing at the run's speed"),
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod speed_lock_tests {
    #[test]
    fn a_locked_run_refuses_other_speeds_only() {
        assert!(super::speed_lock(Some("2"), 2).is_ok());
        assert_eq!(
            super::speed_lock(Some("2"), 1).unwrap_err().code,
            "speed_locked"
        );
        assert!(super::speed_lock(None, 1).is_ok());
        assert!(super::speed_lock(Some(""), 4).is_ok());
    }

    #[test]
    fn an_order_counts_as_an_input_order_only_when_its_timing_used_the_game_input() {
        use serde_json::json;
        let by_command = json!({"parts": {"other": [1, 9], "verify": [1, 3]}, "total": 13});
        assert_eq!(
            super::input_orders_row("hoi4_army_create", &by_command),
            None
        );
        let by_mouse =
            json!({"parts": {"input.click": [2, 212], "other": [1, 432]}, "total": 3251});
        let a = super::input_orders_row("hoi4_officer_corps", &by_mouse).unwrap();
        let b = super::input_orders_row("hoi4_officer_corps", &by_mouse).unwrap();
        assert_eq!(
            (a["tool"].clone(), a["ms"].clone()),
            (json!("hoi4_officer_corps"), json!(3251))
        );
        // the running totals grow by one order and its seconds (other tests may add their own in between)
        assert!(b["count"].as_u64().unwrap() > a["count"].as_u64().unwrap());
        assert!(b["seconds"].as_f64().unwrap() >= a["seconds"].as_f64().unwrap() + 3.2);
    }
}

/// The session's orders that went by the mouse (an `[order]` whose timing holds an `input.` part): (count, ms).
static INPUT_ORDERS: std::sync::Mutex<(u64, u64)> = std::sync::Mutex::new((0, 0));

/// The `[input_orders]` row for one order that used the game's input (None for an order that went by command):
/// this order's tool and ms, and the session's running count and seconds (a bed reads the difference over its
/// window; the target is near zero).
fn input_orders_row(tool: &str, timing: &Value) -> Option<Value> {
    let used = timing["parts"]
        .as_object()
        .is_some_and(|p| p.keys().any(|k| k.starts_with("input.")));
    if !used {
        return None;
    }
    let ms = timing["total"].as_u64().unwrap_or(0);
    let mut total = INPUT_ORDERS.lock().unwrap_or_else(|e| e.into_inner());
    total.0 += 1;
    total.1 += ms;
    Some(json!({"tool": tool, "ms": ms, "count": total.0,
        "seconds": (total.1 as f64 / 100.0).round() / 10.0}))
}

/// The order kind an `[order]` timing line is filed under: the tool without its prefix, with
/// the variant that changes its input path (a move of listed divisions, a halt, a plan mode).
fn order_kind(name: &str, arguments: &Value) -> String {
    let base = name.trim_start_matches("hoi4_");
    let has = |k: &str| arguments.get(k).is_some_and(|v| !v.is_null());
    let variant = match base {
        "army_move" if has("divisions") => "divisions",
        "army_move" if has("halt") => "halt",
        "army_plan" if has("mode") && !has("execute") => "mode",
        "army_plan" if has("clear_orders") => "clear",
        "army_plan" if has("delete_order") => "delete",
        _ => "",
    };
    if variant.is_empty() {
        base.to_string()
    } else {
        format!("{base}.{variant}")
    }
}

/// what hoi4_army_plan's `assign` or `distribute` asks.
enum PlanAssign {
    Order {
        order: i32,
        divisions: Option<Vec<String>>,
        count: Option<usize>,
    },
    Distribute {
        weights: BTreeMap<i32, f64>,
    },
}

fn plan_assign_args(assign: Option<&Value>, distribute: Option<&Value>) -> Result<PlanAssign> {
    let bad = |m: &str| Error::new("invalid_arguments", m.to_string());
    if let Some(a) = assign {
        let order = a["order"]
            .as_i64()
            .filter(|o| (1..=i64::from(i32::MAX)).contains(o))
            .ok_or_else(|| bad("assign.order: an order id from the plan read-back"))?
            as i32;
        let divisions = match a.get("divisions") {
            None | Some(Value::Null) => None,
            Some(Value::Array(l)) if !l.is_empty() && l.len() <= 512 => Some(
                l.iter()
                    .map(|d| {
                        d.as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 64)
                            .map(str::to_string)
                            .ok_or_else(|| {
                                bad("assign.divisions: division ids as hoi4_armies lists them")
                            })
                    })
                    .collect::<Result<Vec<_>>>()?,
            ),
            _ => return Err(bad("assign.divisions: 1..512 division ids")),
        };
        let count = match a.get("count") {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_u64()
                    .filter(|n| (1..=512).contains(n))
                    .ok_or_else(|| bad("assign.count: 1..512"))? as usize,
            ),
        };
        if divisions.is_some() == count.is_some() {
            return Err(bad("assign takes divisions or count, one of them"));
        }
        if let Some(o) = a.as_object() {
            if o.keys()
                .any(|k| !["order", "divisions", "count"].contains(&k.as_str()))
            {
                return Err(bad("assign: order with divisions or count"));
            }
        }
        return Ok(PlanAssign::Order {
            order,
            divisions,
            count,
        });
    }
    let mut weights = BTreeMap::new();
    match distribute {
        Some(Value::Bool(true)) => {}
        Some(Value::Object(o)) => {
            if o.keys().any(|k| k != "weights") {
                return Err(bad("distribute: true or {weights: {order id: weight}}"));
            }
            for (k, v) in o
                .get("weights")
                .and_then(Value::as_object)
                .ok_or_else(|| bad("distribute.weights: {order id: weight}"))?
            {
                let id: i32 = k
                    .parse()
                    .ok()
                    .filter(|i| *i > 0)
                    .ok_or_else(|| bad("distribute.weights: keys are front order ids"))?;
                let w = v
                    .as_f64()
                    .filter(|w| w.is_finite() && *w >= 0.0)
                    .ok_or_else(|| bad("distribute.weights: weights are numbers 0 or more"))?;
                weights.insert(id, w);
            }
        }
        _ => return Err(bad("distribute: true or {weights: {order id: weight}}")),
    }
    Ok(PlanAssign::Distribute { weights })
}

/// A front stated exactly: explicit provinces, or the own border against a tag, optionally a parent
/// order or an existing front order to re-path. None when the call states none of these (the drag decides).
struct FrontStated {
    provinces: Option<Vec<i32>>,
    /// one tag or several (every border of the group in one call, each piece its own root)
    against: Option<(Vec<String>, Option<Vec<i32>>)>,
    /// the country whose side of the border the front stands on (default the player): the volunteers'
    /// host, so their army holds the host's front against its enemy
    host: Option<String>,
    /// with a host, the state the front faces (`state_id`): when that country holds it,
    /// the line runs along that state only (a force abroad attacks one state at a time, as our own
    /// armies do), else along the whole border
    facing: Option<i32>,
    parent: Option<i32>,
    replace: Option<i32>,
    /// F56: an army group's front split by army (the UI's default for a group): each army a sub-front by its share
    split_by_army: bool,
}

/// bridge c9 slice 3: one battle-plan order of an own army deleted by orders.delete. The order must be in the
/// group's tree as the module reads it; Some(reply) when the module posted it (the read-back in `settle` decides),
/// Err when the game's own check refused it, None when the module did not post (the delete tool decides).
fn delete_in_process(
    process: &dyn Process,
    ch: &mut inproc::Channel,
    army: &str,
    order: i32,
) -> Result<Option<Value>> {
    let group = ui::read(process, |r, i| armies::group_address(r, i, army))?;
    let tree = group_tree(process, ch, group)?;
    let nodes = inproc_orders::tree_nodes(&tree)?;
    if !inproc_orders::all_ids(&nodes).contains(&order) {
        return Err(Error::new(
            "invalid_arguments",
            format!("order {order} is not in {army}'s plan"),
        ));
    }
    let req = inproc_orders::request("orders.delete", group, order, &[], None, None)?;
    delete_outcome(ch.orders_post(req)?)
}

/// live probe 13+ (pure): state_id is needed unless the front is stated (against / provinces) for the in-process path.
fn front_state_arg(v: Option<&Value>, stated: bool) -> Result<Option<i32>> {
    match v {
        None | Some(Value::Null) if stated => Ok(None),
        _ => v
            .and_then(Value::as_i64)
            .filter(|v| (1..4096).contains(v))
            .map(|v| Some(v as i32))
            .ok_or_else(|| Error::new("invalid_arguments", "state_id must be 1..4095")),
    }
}

/// narrow:true (pure): own_states (1..12, side by side) are the stretch of the drag; no from_state / from_states.
fn narrow_segment(args: &serde_json::Map<String, Value>) -> Result<Vec<i32>> {
    if args.get("from_state").is_some() || args.get("from_states").is_some() {
        return Err(Error::new(
            "invalid_arguments",
            "narrow takes own_states as the stretch; no from_state / from_states",
        ));
    }
    args.get("own_states")
        .and_then(Value::as_array)
        .filter(|a| (1..=12).contains(&a.len()))
        .and_then(|a| {
            a.iter()
                .map(|v| v.as_i64().filter(|x| (1..4096).contains(x)).map(|x| x as i32))
                .collect::<Option<Vec<i32>>>()
        })
        .ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "narrow needs own_states: 1..12 own state ids side by side, and state_id (the state across)",
            )
        })
}

/// live F24 (pure): a front drawn along a stretch of own states whose new line holds states outside the stretch:
/// {orders, span_states, outside, asked}; None when it holds only the stretch (or no new order stands).
/// A front order's set path (an existing order given a new line): its id and its line before.
fn front_set_path(e: &Value) -> Option<(i32, Vec<i32>)> {
    let sp = &e["coverage"]["set_path"];
    let order = i32::try_from(sp["order"].as_i64()?).ok()?;
    let before = sp["before"]
        .as_array()?
        .iter()
        .filter_map(|v| v.as_i64().and_then(|v| i32::try_from(v).ok()));
    Some((order, before.collect()))
}

/// A front order's verdict from its noted expectation (plan_judge::KIND, taken before the post) and the army's top
/// order ids, plan and (for a set path) the order's line read now: the same rule for the post's own read and a look.
fn front_verdict(e: &Value, now: &[i32], plan: &Value, line: Option<&[i32]>) -> journal::Outcome {
    let i32s = |v: &Value| -> Vec<i32> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_i64().and_then(|x| i32::try_from(x).ok()))
            .collect()
    };
    let before = i32s(&e["before"]);
    let asked = e["asked"].as_array().map(|_| i32s(&e["asked"]));
    let mut detail = json!({"army": e["army"], "orders": now.len(), "order_ids": now});
    if !e["coverage"].is_null() {
        detail["coverage"] = e["coverage"].clone();
    }
    // review 1210 S2-1: a new path for an existing (non-root) order keeps its id: read by its own line
    if let Some((_, before_line)) = front_set_path(e) {
        detail["line_after"] = json!(line);
        return readback::path_set(&before_line, line).outcome(detail);
    }
    // 06:53: verified by the new order holding exactly the named divisions, every old order standing
    if let (Some(ids), false) = (e["only_ids"].as_array(), e["partial_before"].is_null()) {
        let ids: Vec<String> = ids
            .iter()
            .filter_map(|d| d.as_str().map(str::to_string))
            .collect();
        let (ok, taken) = armies::partial_front(&e["partial_before"], plan, &ids);
        // F62 (w27b): the new front's own line, and how much wider than the asked border it runs
        if let Some(row) = plan
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["id"] == taken["new_order"]))
        {
            detail["line"] = row["line"].clone();
        }
        if let Some(w) = asked
            .as_ref()
            .and_then(|a| stretch_wider(&before, now, plan, a))
        {
            detail["wider_than_asked"] = w;
        }
        // F61: an area defence of the same army takes the named divisions back within a game day
        detail["will_be_retaken"] = armies::area_defence_retake(plan, None);
        detail["taken"] = taken;
        return match ok {
            Some(true) => journal::Outcome::Reached(detail),
            Some(false) => journal::Outcome::Diverged(detail),
            None => journal::Outcome::Unknown,
        };
    }
    // A REPEAT FRONT IS JUDGED BY THE DIVISIONS IT PUT ON THE STANDING ROOTS (a 1936 bed: 17 of 20
    // repeat fronts closed NotApplied on "no new order id" while their divisions were assigned):
    // no root drawn and divisions moved: Reached when the army's roots now hold every division
    // they held before plus the moved ones, Unchanged when none more (re-read while the post may
    // not have run yet), Diverged in between
    if let Some(v) = repeat_verdict(&e["coverage"], now, plan) {
        detail["held_after"] = json!(v.1);
        return v.0.outcome(detail);
    }
    if !e["cut"].is_null() {
        detail["front_cut"] = e["cut"].clone();
        // live probe 13+ (probe-b): the game bound the root to its whole theatre section (27 states); a new order
        // stands: placed, with the span it really holds, so an offensive can be attached
        if let Some(w) = wider_front(&before, now, plan) {
            detail["wider_than_asked"] = w;
            return journal::Outcome::Reached(detail);
        }
        return journal::Outcome::Diverged(detail);
    }
    // live F24 (w14b): a narrow drag answered Verified with a line over 9 states: a drawn stretch says what its line
    // really holds
    if let Some(w) = asked
        .as_ref()
        .and_then(|a| stretch_wider(&before, now, plan, a))
    {
        detail["wider_than_asked"] = w;
    }
    settle::order_ids_growth(&before, now).outcome(detail)
}

/// A repeat front's verdict (pure): None unless the call drew no root and moved divisions onto
/// the standing ones (coverage `roots` empty, `assigned` moved > 0, `held_before` known); else the
/// verdict and the distinct divisions the army's top orders (`now`) hold in `plan`.
fn repeat_verdict(cov: &Value, now: &[i32], plan: &Value) -> Option<(settle::Verdict, usize)> {
    if !cov["roots"].as_array().is_some_and(Vec::is_empty) {
        return None;
    }
    let moved: u64 = cov["assigned"]
        .as_array()?
        .iter()
        .filter_map(|a| a["moved"].as_u64())
        .sum();
    let before = cov["held_before"].as_u64()?;
    if moved == 0 {
        return None;
    }
    let held: std::collections::BTreeSet<&str> = plan
        .as_array()?
        .iter()
        .filter(|r| {
            r["id"]
                .as_i64()
                .is_some_and(|id| now.iter().any(|n| i64::from(*n) == id))
        })
        .flat_map(|r| {
            r["division_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
        })
        .collect();
    let after = held.len() as u64;
    let v = if after >= before + moved {
        settle::Verdict::Reached
    } else if after > before {
        settle::Verdict::Diverged
    } else {
        settle::Verdict::Unchanged
    };
    Some((v, held.len()))
}

fn stretch_wider(before: &[i32], now: &[i32], plan: &Value, asked: &[i32]) -> Option<Value> {
    let mut w = wider_front(before, now, plan)?;
    let outside: Vec<i64> = w["span_states"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .filter(|s| !asked.iter().any(|a| i64::from(*a) == *s))
        .collect();
    if outside.is_empty() {
        return None;
    }
    w["outside"] = json!(outside);
    w["asked"] = json!(asked);
    w["why"] =
        json!("the game extended the drawn stretch along the border; the line holds these states");
    Some(w)
}

/// live F24 (pure): a narrow drag the screen could not draw is `narrow_unavailable`, with what to do instead.
fn narrow_refusal(narrow: bool, state: i32, stretch: Option<&[i32]>, e: Error) -> Error {
    if !narrow || e.code != "input_geometry_unverified" {
        return e;
    }
    Error::new(
        "narrow_unavailable",
        format!(
            "the contact of own states {stretch:?} toward state {state} could not be drawn ({}); nothing was placed. \
             The in-process front against the enemy (against + own_states) is placed on the game's whole section (wider_than_asked)",
            e.message
        ),
    )
    .with_data(json!({"state": state, "own_states": stretch, "cause": e.code}))
}

/// live probe 13+ (pure): a front the game bound wider than asked: the new orders and every state their lines hold
/// (None when no new order stands).
fn wider_front(before: &[i32], now: &[i32], plan: &Value) -> Option<Value> {
    let new: Vec<i64> = now
        .iter()
        .filter(|id| !before.contains(id))
        .map(|&id| i64::from(id))
        .collect();
    if new.is_empty() {
        return None;
    }
    let mut states: Vec<i64> = plan
        .as_array()
        .or_else(|| plan["plan"].as_array())
        .into_iter()
        .flatten()
        .filter(|o| o["id"].as_i64().is_some_and(|i| new.contains(&i)))
        .flat_map(|o| o["line"]["states"].as_array().cloned().unwrap_or_default())
        .filter_map(|v| v.as_i64())
        .collect();
    states.sort_unstable();
    states.dedup();
    Some(
        json!({"orders": new, "span_states": states, "span": states.len(),
        "why": "the game binds a front root to its whole theatre front section; the line holds these states"}),
    )
}

/// live probe 13+ (pure): the offensive's objective inside `state` when the caller names none: the state's largest
/// victory point, else the state's province farthest from the army's front line, else None (the old stroke).
/// live F23: for the stroke (`stroke`: no in-process line) the state's province NEAREST the front instead (a stroke
/// at the far side's depth was taken to another state; A3's near one reached the state).
/// Whether an offensive with `states` (a line across states side by side) goes by the game's NewFront command
/// (pure): a plain new line (no exact target line, no spearhead, no replace_order) whenever family orders serves.
/// Before, every `states` offensive took the X stroke, so a batch refused it ui_route_only.
fn across_by_command(
    target_given: bool,
    spearhead: bool,
    replace: bool,
    orders_route: bool,
) -> bool {
    !target_given && !spearhead && !replace && orders_route
}

#[cfg(test)]
#[test]
fn an_offensive_across_states_goes_by_command_when_orders_serves() {
    assert!(across_by_command(false, false, false, true));
    assert!(
        !across_by_command(false, false, false, false),
        "no route: the stroke, as before"
    );
    assert!(
        !across_by_command(true, false, false, true),
        "an exact line keeps its own route"
    );
    assert!(
        !across_by_command(false, true, false, true),
        "a spearhead keeps orders2"
    );
    assert!(
        !across_by_command(false, false, true, true),
        "a new path keeps set_path"
    );
}

/// hoi4_supply summary:true (pure): no division, province or state rows; the supply nodes kept (node, kind, province,
/// railway level: where supply comes from as the line advances); the overdrawn provinces worst first (40 at most), the
/// other short lists cut to 10.
fn supply_summary_trim(o: &mut serde_json::Map<String, Value>) {
    for key in ["divisions", "provinces", "states"] {
        o.remove(key);
    }
    for key in ["below_70", "below_50", "shortages"] {
        if let Some(list) = o.get_mut(key).and_then(Value::as_array_mut) {
            list.truncate(10);
        }
    }
    if let Some(list) = o
        .get_mut("overdrawn_provinces")
        .and_then(Value::as_array_mut)
    {
        list.sort_by(|a, b| {
            b["shortfall"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&a["shortfall"].as_f64().unwrap_or(0.0))
        });
        list.truncate(40);
    }
}

/// The provinces of `provinces` our country controls now (None when the controllers or the player cannot be read).
fn held_by_player(
    process: &dyn Process,
    provinces: &[i32],
) -> Option<std::collections::BTreeSet<i32>> {
    if provinces.is_empty() {
        return Some(std::collections::BTreeSet::new());
    }
    ui::read(process, |r, i| {
        let player = crate::game::context_from_reader(r, i)?.player;
        let c = states::province_controllers(r, i, provinces)?;
        Ok(c.into_iter()
            .filter(|(_, t)| *t == player)
            .map(|(p, _)| p)
            .collect::<std::collections::BTreeSet<i32>>())
    })
    .ok()
}

/// (pure) the objective's candidates in a state: its victory points and provinces we do not control (all of them
/// when the controllers are unread). The game's NewFront makes nothing toward a target already on its own front.
fn objective_candidates(
    vps: Option<&[(i32, f64)]>,
    provinces: &[i32],
    held: Option<&std::collections::BTreeSet<i32>>,
) -> (Option<Vec<(i32, f64)>>, Vec<i32>) {
    let free = |p: &i32| held.is_none_or(|h| !h.contains(p));
    (
        vps.map(|v| v.iter().copied().filter(|(p, _)| free(p)).collect()),
        provinces.iter().copied().filter(free).collect(),
    )
}

fn default_objective(
    stroke: bool,
    vps: Option<&[(i32, f64)]>,
    provinces: &[i32],
    front: &[(f64, f64)],
    at: impl Fn(i32) -> Option<(f64, f64)>,
) -> Option<i32> {
    let near = |q: (f64, f64)| {
        front
            .iter()
            .map(|f| (f.0 - q.0).powi(2) + (f.1 - q.1).powi(2))
            .fold(f64::INFINITY, f64::min)
    };
    if stroke && !front.is_empty() {
        if let Some((p, _)) = provinces
            .iter()
            .filter_map(|&p| at(p).map(|q| (p, near(q))))
            .min_by(|a, b| a.1.total_cmp(&b.1))
        {
            return Some(p);
        }
    }
    if let Some(&(p, _)) = vps.and_then(|v| {
        v.iter()
            .filter(|(p, _)| provinces.is_empty() || provinces.contains(p))
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }) {
        return Some(p);
    }
    if front.is_empty() {
        return None;
    }
    provinces
        .iter()
        .filter_map(|&p| at(p).map(|q| (p, near(q))))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(p, _)| p)
}

/// The province ids of every front line in a plan read back (`plan[].line.ids`).
fn plan_line_ids(plan: &Value) -> Vec<i32> {
    plan.as_array()
        .or_else(|| plan["plan"].as_array())
        .into_iter()
        .flatten()
        .flat_map(|o| o["line"]["ids"].as_array().cloned().unwrap_or_default())
        .filter_map(|v| v.as_i64().map(|v| v as i32))
        .collect()
}

/// live c9 READ 1 (pure): moving_to, plan_order and in_combat on each division row by its id (null when unread).
fn attach_division_orders(
    rows: &mut [Value],
    orders: Option<&std::collections::BTreeMap<String, Value>>,
) {
    for row in rows {
        let found = row["id"]
            .as_str()
            .and_then(|id| orders.and_then(|m| m.get(id)));
        for k in ["moving_to", "plan_order", "in_combat"] {
            row[k] = found.map_or(Value::Null, |f| f[k].clone());
        }
    }
}

/// live F30 (pure): unexecuted orders with divisions, and the ids of those holding none.
fn split_unexecuted(all: Vec<(i32, usize)>) -> (Vec<(i32, usize)>, Vec<i32>) {
    let (held, empty): (Vec<_>, Vec<_>) = all.into_iter().partition(|(_, d)| *d > 0);
    (held, empty.into_iter().map(|(o, _)| o).collect())
}

/// D14 (pure): the action of `hoi4_army_offensive` as journaled.
struct OffensiveAction<'a> {
    army: &'a str,
    state: i32,
    parent_chosen: Option<i32>,
    through: Option<i32>,
    chosen: Option<i32>,
    by_line: bool,
    across: Option<&'a [i32]>,
    spearhead: bool,
}

fn offensive_action(a: &OffensiveAction<'_>) -> Value {
    let mut action = json!({"kind":"army_offensive","army":a.army,"state_id":a.state});
    if let Some(p) = a.parent_chosen {
        action["parent_chosen"] = json!(p);
    }
    if let Some(p) = a.through {
        action["province_id"] = json!(p);
    }
    if let Some(p) = a.chosen {
        action["objective_chosen"] = json!(p);
    }
    if a.by_line {
        action["objective_line"] = json!(true);
    }
    if let Some(st) = a.across {
        action["states"] = json!(st);
    }
    if a.spearhead {
        action["spearhead"] = json!(true);
    }
    action
}

/// D14 (pure): the settle detail of `hoi4_army_plan` (live F30: orders without divisions named apart).
fn plan_detail(army: &str, executing: bool, unexecuted: &[(i32, usize)], empty: &[i32]) -> Value {
    let mut detail = json!({"army":army,"executing":executing,
        "unexecuted":unexecuted.iter().map(|(o, d)| json!({"order":o,"divisions":d})).collect::<Vec<_>>()});
    if !empty.is_empty() {
        detail["plan_order_without_divisions"] = json!({"orders": empty});
    }
    detail
}

/// D14 (pure): the answer of a named move whose divisions all march on or stand in the province already (F38).
fn already_ordered(
    action: Value,
    army: &str,
    ids: &[String],
    (on_way, there): (usize, usize),
    headings: &std::collections::BTreeMap<String, i32>,
) -> Value {
    let moving_to: serde_json::Map<String, Value> = ids
        .iter()
        .map(|d| {
            (
                d.clone(),
                json!(headings.get(d).copied().filter(|h| *h > 0)),
            )
        })
        .collect();
    json!({"receipt": {"status": "Verified", "action": action,
        "detail": {"army": army, "divisions": ids.len(), "divisions_heading": on_way,
            "divisions_there": there, "already_ordered": true, "moving_to": moving_to,
            "note": "already heading or standing there: nothing was sent"}}})
}

/// D17 (07:33, pure): the `hoi4_army_detach` receipt detail: where each division now is, the army they joined
/// (`joined`: the new army's name without `into`), and what is left of the source (`source_left`: its division count,
/// `source_gone`: true when the game dropped the emptied army; both null for divisions that stood outside any army).
fn detach_detail(
    army: &str,
    ids: &[String],
    now: &[Option<String>],
    source: Option<Option<u64>>,
) -> Value {
    let joined = now
        .first()
        .cloned()
        .flatten()
        .filter(|a| now.iter().all(|x| x.as_deref() == Some(a.as_str())));
    json!({"army": army, "divisions": ids, "now_in": now, "joined": joined,
        "source_left": source.flatten(), "source_gone": source.map(|s| s.is_none())})
}

/// D14 (pure): the action of a whole-army `hoi4_army_move` (F35: with the province it chose).
fn move_action(army: &str, state: i32, province: Option<i32>, chosen: Value) -> Value {
    let mut action =
        json!({"kind":"army_move","army":army,"state_id":state,"province_id":province});
    if !chosen.is_null() {
        action["province_chosen"] = chosen;
    }
    action
}

/// D14 (pure): F36's refusal of a front on a state the army cannot walk to.
fn cannot_reach_error(
    army: &str,
    state: i32,
    enemy: &str,
    near: &[(i32, f64)],
    row: Value,
) -> Error {
    Error::new(
        "army_cannot_reach",
        format!(
            "no division of {army} can walk to state {state} over own or passage ground; nothing was placed. \
             Fronts it can stand on against {enemy}: {:?}",
            near.iter().map(|x| x.0).collect::<Vec<_>>()
        ),
    )
    .with_data(json!({
        "state": state,
        "army": army,
        "enemy": enemy,
        "nearest_reachable_border_states": near
            .iter()
            .map(|(s, _)| json!({"state_id": s}))
            .collect::<Vec<_>>(),
        "reach": row,
    }))
}

/// D14 (pure): the answer of an air order; a mission carries its reach (F40) when the map was readable.
fn air_answer(receipt: Value, result: Value, wings_after: Vec<Value>, reach: Value) -> Value {
    let mut answer = json!({"receipt":receipt,"result":result,"wings_after":wings_after});
    if !reach.is_null() {
        answer["reach"] = reach;
    }
    answer
}

/// D14 (pure): F40's refusal of an air mission no named wing reaches.
fn out_of_range_error(region: i32, reach: Value) -> Error {
    Error::new(
        "region_out_of_range",
        format!(
            "no named wing reaches region {region} from its base; nothing was sent. Rebase (hoi4_air_rebase) to one of {} \
             (none because: {}; nearest own bases: {}; wings: {})",
            reach["rebase_to"],
            reach["rebase_none"],
            reach["nearest_bases"],
            reach["wings"]
        ),
    )
    .with_data(reach)
}

/// round 22 (pure): the named divisions a battle-plan order holds, by order (plan_order > 0 in the division rows).
fn held_by_order(
    ids: &[String],
    orders: &std::collections::BTreeMap<String, Value>,
) -> std::collections::BTreeMap<i64, Vec<String>> {
    let mut out: std::collections::BTreeMap<i64, Vec<String>> = Default::default();
    for d in ids {
        if let Some(o) = orders
            .get(d)
            .and_then(|r| r["plan_order"].as_i64())
            .filter(|o| *o > 0)
        {
            out.entry(o).or_default().push(d.clone());
        }
    }
    out
}

/// round 22 (pure): what hold took off which order, and each division's plan_order read back afterwards (0 = none;
/// `still_held` names any an order still holds).
fn unassign_report(
    held: &std::collections::BTreeMap<i64, Vec<String>>,
    after: &std::collections::BTreeMap<String, Value>,
) -> Value {
    let read = |d: &String| {
        after
            .get(d)
            .map(|r| r["plan_order"].clone())
            .unwrap_or(Value::Null)
    };
    let still: Vec<&String> = held
        .values()
        .flatten()
        .filter(|d| read(d).as_i64().is_some_and(|o| o > 0))
        .collect();
    json!({
        "orders": held.iter().map(|(o, ds)| json!({"order": o, "divisions": ds,
            "plan_order_after": ds.iter().map(|d| (d.clone(), read(d))).collect::<serde_json::Map<_, _>>()}))
            .collect::<Vec<_>>(),
        "count": held.values().map(Vec::len).sum::<usize>(),
        "still_held": still,
        "reassign": "hoi4_army_plan assign {order, divisions} puts them back on an order",
    })
}

/// round 22: take the named divisions of `army` off their battle-plan orders through the game's own unassign
/// (COrderUnassignCommand with the plan bar's flags: +0x48 0 = they stay in the army, +0x49 1 = the army group's
/// orders too; 1.20.1 UI 0x1025c1890), then read their plan_order back.
fn unassign_divisions(process: &dyn Process, army: &str, ids: &[String]) -> Result<Value> {
    // F61 (w27b: plan_order 0 at H+6, 40 again at H+14): under an area defence the unassign does not last
    let retake = ui::read(process, |r, i| {
        armies::orders::of_named(r, i, army, &Default::default())
    })
    .map(|p| armies::area_defence_retake(&Value::from(p), None))
    .unwrap_or(Value::Null);
    let with_retake = |mut v: Value| {
        v["will_be_retaken"] = retake.clone();
        v
    };
    let before = ui::read(process, armies::division_orders)?;
    let held = held_by_order(ids, &before);
    if held.is_empty() {
        return Ok(with_retake(unassign_report(&held, &before)));
    }
    let mut ch = inproc::route("orders2").ok_or_else(|| {
        Error::new(
            "unassign_unavailable",
            "taking divisions off their orders needs the in-process orders2 family; nothing was sent",
        )
    })?;
    let group = ui::read(process, |r, i| armies::group_address(r, i, army))?;
    let named: Vec<String> = held.values().flatten().cloned().collect();
    let ptrs = ui::read(process, |r, i| armies::division_ptrs(r, i, &named))?;
    let req = inproc_orders::request2("orders2.unassign", group, &[0, 1], &[], &ptrs, None)?;
    let reply = ch.orders_post(req)?;
    if inproc::game_refused(&reply) {
        return Err(inproc::refused_error("unassign"));
    }
    if !inproc::all_posted(&reply) {
        return Err(Error::new(
            "inproc_refused",
            format!(
                "the module did not post the unassign: {}",
                reply["reason"]
                    .as_str()
                    .or(reply["error"].as_str())
                    .unwrap_or("?")
            ),
        ));
    }
    let start = std::time::Instant::now();
    loop {
        let after = ui::read(process, armies::division_orders)?;
        let report = unassign_report(&held, &after);
        if report["still_held"].as_array().is_some_and(Vec::is_empty)
            || start.elapsed() > std::time::Duration::from_secs(3)
        {
            if !report["still_held"].as_array().is_some_and(Vec::is_empty) {
                // review 1210 S2-4: posted, not yet seen: the unassign may still run on a later frame
                return Err(Error::new(
                    "unassign_not_seen",
                    "the unassign was posted and an order still holds divisions after 3 s (it may still run); no move was sent",
                )
                .with_data(report));
            }
            return Ok(with_retake(report));
        }
        crate::phase::sleep(std::time::Duration::from_millis(100));
    }
}

/// live F38 (pure): the divisions of a named move that neither march on `p` nor stand in it, each with why: unplaced
/// (no province read), in_combat (held in a battle), heading_elsewhere (marching on another province), not_ordered
/// (standing, no march: the selection or the order missed it).
fn not_moved(
    ids: &[String],
    p: i32,
    headings: &std::collections::BTreeMap<String, i32>,
    at: &std::collections::BTreeMap<String, Option<i32>>,
    orders: Option<&std::collections::BTreeMap<String, Value>>,
) -> Value {
    json!(ids
        .iter()
        .filter_map(|d| {
            let here = at.get(d).copied().flatten();
            let heading = headings.get(d).copied().filter(|h| *h > 0);
            if heading == Some(p) || (here == Some(p) && heading.is_none_or(|h| h == p)) {
                return None;
            }
            let fighting = orders
                .and_then(|m| m.get(d))
                .and_then(|o| o["in_combat"].as_bool());
            let why = if here.is_none() {
                "unplaced"
            } else if fighting == Some(true) {
                "in_combat"
            } else if heading.is_some() {
                "heading_elsewhere"
            } else {
                "not_ordered"
            };
            Some(json!({"id": d, "province": here, "moving_to": heading, "why": why}))
        })
        .collect::<Vec<_>>())
}

/// live F40: the mission reach of the named wings over `region` (aircover::mission_reach), with the region's name;
/// Null when the map geometry is unreadable.
/// F90 (pure): why a named wing is not on the mission after the order, from what the call holds: the wing gone, the
/// game's own check refusing it (the module's per-wing refusals), the region out of its base's range, or the game
/// keeping the mission bit while the wing took no region (its reach and planes ride along to decide).
fn air_wing_reason(
    wing: &str,
    now: Option<&airact::WingSnap>,
    mask: i32,
    region: Option<i32>,
    dispatched: &Value,
    reach: &Value,
) -> Value {
    let Some(n) = now else {
        return json!({"code": "wing_missing", "message": "the wing is not in the own air force after the order (disbanded, merged or renamed)"});
    };
    let reach_row = reach["wings"]
        .as_array()
        .and_then(|a| a.iter().find(|r| r["wing"].as_str() == Some(wing)))
        .cloned()
        .unwrap_or(Value::Null);
    if let Some(f) = dispatched["failed"]
        .as_array()
        .and_then(|a| a.iter().find(|f| f["wing"].as_str() == Some(wing)))
    {
        return json!({"code": "refused_by_game_check", "step": f["step"], "planes": n.planes, "reach": reach_row,
            "message": format!("the game's own check refused the {} for this wing", f["step"].as_str().unwrap_or("order"))});
    }
    let listed = |key: &str| {
        reach[key]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(wing)))
    };
    if listed("out_of_range") {
        return json!({"code": "out_of_range", "planes": n.planes, "reach": reach_row,
            "message": format!("region {} is beyond the range of the wing's base (rebase it nearer: hoi4_air_rebase)", region.unwrap_or(0))});
    }
    if n.planes <= 0 {
        return json!({"code": "no_planes", "planes": n.planes, "message": "the wing has no planes"});
    }
    if n.mission_mask & mask == mask && region.is_some_and(|r| n.region_id != r) {
        return json!({"code": "region_not_taken", "planes": n.planes, "region_id": n.region_id, "reach": reach_row,
            "range_unknown": listed("range_unknown"), "within_bonus_bound": listed("within_bonus_bound"),
            "message": "the game set the mission but the wing took no place in the region (the region command was posted and not refused); its reach and planes are attached"});
    }
    json!({"code": "mission_not_taken", "planes": n.planes, "mission_mask": n.mission_mask, "reach": reach_row,
        "message": "the mission bit is not set on the wing after the order"})
}

fn air_mission_reach(
    process: &dyn Process,
    bases: &[airread::Base],
    wings: &[airread::Wing],
    names: &[String],
    region: i32,
) -> Value {
    let Some(dir) = process
        .identity()
        .and_then(|i| mapdata::game_dir(&i.exe).ok())
    else {
        return Value::Null;
    };
    let Some(g) = aircover::geometry(&dir) else {
        return Value::Null;
    };
    let rows: Vec<aircover::ReachWing<'_>> = names
        .iter()
        .filter_map(|n| {
            wings
                .iter()
                .find(|w| w.name.trim().eq_ignore_ascii_case(n.trim()))
        })
        .map(|w| aircover::ReachWing {
            name: &w.name,
            base_state: w.base_state,
            base_province: bases.iter().find(|b| b.id == w.base_id).map(|b| b.province),
            range_km: w.range_km,
            planes: w.planes,
        })
        .collect();
    let used = |b: &airread::Base| -> i32 {
        wings
            .iter()
            .filter(|w| w.base_id == b.id)
            .map(|w| w.planes)
            .sum()
    };
    let base_rows: Vec<aircover::ReachBase> = bases
        .iter()
        .map(|b| aircover::ReachBase {
            state: b.state,
            province: b.province,
            level: b.capacity / airread::CAPACITY_PER_LEVEL,
            free: b.capacity - used(b),
        })
        .collect();
    let mut v = aircover::mission_reach(&g, region, &rows, &base_rows);
    v["region_name"] = json!(airread::region_display_names(&dir).get(&region));
    v
}

/// D14 (pure): what `hoi4_armies` adds to the armies view: the source of membership and the division orders.
fn armies_extras(
    view: &mut Value,
    in_process: bool,
    orders: Option<&std::collections::BTreeMap<String, Value>>,
) {
    view["army_source"] = json!(if in_process { "in_process" } else { "memory" });
    view["division_orders"] = orders.map_or(Value::Null, |m| json!(m));
}

/// D14 (pure): the `hoi4_province_graph` answer: per land province of the states its state, land neighbours plus
/// straits, the terrain facts and the borders (when the terrain files read; else `terrain_error`). A state the map
/// does not know is left out; lakes and sea provinces a state lists have no land edge.
fn province_graph_answer(
    states: &[i32],
    provinces_of: &dyn Fn(i32) -> Option<Vec<i32>>,
    neighbours: &std::collections::HashMap<i32, Vec<i32>>,
    terrain: std::result::Result<&terrain::MapTerrain, &Value>,
) -> Value {
    let mut rows = Vec::new();
    for &state in states {
        let Some(provinces) = provinces_of(state) else {
            continue;
        };
        for province in provinces {
            let Some(next) = neighbours.get(&province) else {
                continue;
            };
            let mut next = next.clone();
            // the straits from this province count as borders: land units attack over
            // them (the border row names the crossing: special kind "sea")
            if let Ok(t) = &terrain {
                next.extend(t.straits(province));
            }
            next.sort_unstable();
            next.dedup();
            let mut row = json!({"province": province, "state_id": state, "neighbours": next});
            if let Ok(t) = &terrain {
                if let (Some(o), Value::Object(extra)) = (row.as_object_mut(), t.province(province))
                {
                    o.extend(extra);
                }
                row["borders"] = json!(next
                    .iter()
                    .map(|n| t.border(province, *n))
                    .collect::<Vec<_>>());
            }
            rows.push(row);
        }
    }
    let mut out = json!({"provinces": rows, "source": "map files"});
    match terrain {
        Ok(t) => out["rules"] = t.rules(),
        Err(e) => out["terrain_error"] = e.clone(),
    }
    out
}

/// live F36 (pure): the target states of `hoi4_reach`: `state_id` or `state_ids` (1..64 ids 1..4095), not both.
fn reach_state_args(args: &serde_json::Map<String, Value>) -> Result<Vec<i32>> {
    let one = |v: &Value| {
        v.as_i64()
            .filter(|v| (1..4096).contains(v))
            .map(|v| v as i32)
    };
    let bad = || {
        Error::new(
            "invalid_arguments",
            "give state_id (1..4095) or state_ids (1 to 64 of them)",
        )
    };
    match (args.get("state_id"), args.get("state_ids")) {
        (Some(v), None) => Ok(vec![one(v).ok_or_else(bad)?]),
        (None, Some(Value::Array(a))) if !a.is_empty() && a.len() <= 64 => {
            a.iter().map(|v| one(v).ok_or_else(bad)).collect()
        }
        _ => Err(bad()),
    }
}

/// live F36: `hoi4_reach`: per target state, which own divisions reach it by land (reach.rs).
fn reach_read(process: &dyn Process, ids: &[i32]) -> Result<Value> {
    use std::collections::{BTreeSet, HashMap};
    let started = std::time::Instant::now();
    let exe = &process
        .identity()
        .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
        .exe;
    let dir = mapdata::game_dir(exe)?;
    let nb = reach::neighbours(&dir)?;
    let index = mapdata::state_province_index(&dir)?;
    let view = armies::armies_with(
        process,
        inproc_armies::prefetch(crate::game::date_raw(process).ok()).as_ref(),
    )?;
    let at = ui::read(process, armies::division_provinces)?;
    let place = |id: &str| at.get(id).copied().flatten();
    let mut armies_list: Vec<reach::Army> = view["armies"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            let divs = a["divisions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|d| (d.to_string(), place(d)))
                .collect();
            (a["army"].as_str().unwrap_or("?").to_string(), divs)
        })
        .collect();
    let loose: Vec<(String, Option<i32>)> = view["unassigned"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|d| (d.to_string(), place(d)))
        .collect();
    if !loose.is_empty() {
        armies_list.push(("(unassigned)".to_string(), loose));
    }
    // ports: own naval bases (memory) plus the naval bases the target and neighbouring state files place
    let mut ports: BTreeSet<i32> = ui::read(process, naval::naval_base_provinces)
        .unwrap_or_default()
        .into_iter()
        .collect();
    let mut state_of: HashMap<i32, i32> = HashMap::new();
    for (s, ps) in index.iter() {
        for p in ps {
            state_of.insert(*p, *s);
        }
    }
    let mut files: BTreeSet<i32> = BTreeSet::new();
    for id in ids {
        files.insert(*id);
        for p in index.get(id).into_iter().flatten() {
            for q in nb.get(p).into_iter().flatten() {
                if let Some(s) = state_of.get(q) {
                    files.insert(*s);
                }
            }
        }
    }
    for s in files {
        if let Ok(t) = railway::state_text(&dir, s) {
            ports.extend(railway::parse_naval_base_provinces(&t));
        }
    }
    let empty: Vec<i32> = Vec::new();
    let (own, passage, rows, read_count) = ui::read(process, |r, i| {
        let (own, passage) = diplomacy_state::passage_tags(r, i)?;
        let mut tags: HashMap<i32, String> = HashMap::new();
        let mut cache: HashMap<i32, Option<String>> = HashMap::new();
        let mut controller = |p: i32| -> Option<String> {
            if let Some(c) = cache.get(&p) {
                return c.clone();
            }
            let c = states::province_controller_id(r, i, p)
                .ok()
                .flatten()
                .and_then(|t| {
                    if let Some(n) = tags.get(&t) {
                        return Some(n.clone());
                    }
                    let n = states::tag_name(r, i, t).ok()?;
                    tags.insert(t, n.clone());
                    Some(n)
                });
            cache.insert(p, c.clone());
            c
        };
        let w = reach::World {
            neighbours: &nb,
            own: &own,
            passage: &passage,
            ports: &ports,
            state_of: &state_of,
        };
        let rows: Vec<Value> = ids
            .iter()
            .map(|s| {
                let provinces = index.get(s).unwrap_or(&empty);
                reach::reach_one(
                    &reach::Target {
                        state: *s,
                        provinces,
                    },
                    &armies_list,
                    &w,
                    &mut controller,
                )
            })
            .collect();
        drop(controller);
        Ok((own.clone(), passage.clone(), rows, cache.len()))
    })?;
    Ok(reach::answer(
        rows,
        &own,
        &passage,
        read_count,
        started.elapsed().as_secs_f64() * 1000.0,
    ))
}

/// live F35: the move default's inputs: the state's victory points and controllers, the own tag and the army's
/// centre (mean position of its divisions); None when any read fails (the old any-province move then).
fn move_default_province(
    process: &dyn Process,
    dir: &std::path::Path,
    state: i32,
    army: &str,
) -> Option<(i32, &'static str)> {
    let provinces = mapdata::state_provinces(dir, state).ok()?;
    let vps = mapdata::state_victory_points(dir)
        .ok()
        .and_then(|m| m.get(&state).cloned())
        .unwrap_or_default();
    let (ctl, own) = ui::read(process, |r, i| {
        Ok((
            states::province_controllers(r, i, &provinces)?,
            states::tag_name(r, i, fleetmem::own_tag(r, i)?)?,
        ))
    })
    .ok()?;
    let pos = mapdata::positions(dir).ok()?;
    let ids = ui::read(process, |r, i| armies::army_division_ids(r, i, army)).unwrap_or_default();
    let at = ui::read(process, armies::division_provinces).unwrap_or_default();
    let pts: Vec<(f64, f64)> = ids
        .iter()
        .filter_map(|d| at.get(d).copied().flatten())
        .filter_map(|p| pos.get(&p).copied())
        .collect();
    let from = (!pts.is_empty()).then(|| {
        let n = pts.len() as f64;
        (
            pts.iter().map(|p| p.0).sum::<f64>() / n,
            pts.iter().map(|p| p.1).sum::<f64>() / n,
        )
    });
    states::default_province(&vps, &ctl, &own, from, &pos)
}

/// live F36: state X and the own states holding a province that borders X by land (the
/// span a front asked on X may hold); None when a read fails or no own province borders X.
fn front_border_states(process: &dyn Process, state: i32) -> Option<Vec<i32>> {
    let dir = mapdata::game_dir(&process.identity()?.exe).ok()?;
    let nb = reach::neighbours(&dir).ok()?;
    let index = mapdata::state_province_index(&dir).ok()?;
    let inside = index.get(&state)?;
    let around: Vec<i32> = inside
        .iter()
        .flat_map(|p| nb.get(p).into_iter().flatten().copied())
        .filter(|q| !inside.contains(q))
        .collect();
    let (own, ctl) = ui::read(process, |r, i| {
        Ok((
            states::tag_name(r, i, fleetmem::own_tag(r, i)?)?,
            states::province_controllers(r, i, &around)?,
        ))
    })
    .ok()?;
    let mut out: Vec<i32> = index
        .iter()
        .filter(|(_, ps)| ctl.iter().any(|(p, c)| *c == own && ps.contains(p)))
        .map(|(s, _)| *s)
        .collect();
    if out.is_empty() {
        return None;
    }
    out.push(state);
    out.sort_unstable();
    out.dedup();
    Some(out)
}

/// for each army in `armies`, the hostile states bordering the own states its divisions stand
/// in (reach::front_states_from), as {state_id, controller, borders, divisions}; an army whose reads fail is left out.
fn army_front_states(
    process: &dyn Process,
    armies: &[String],
) -> std::collections::BTreeMap<String, Vec<Value>> {
    use std::collections::HashMap;
    let out = std::collections::BTreeMap::new();
    if armies.is_empty() {
        return out;
    }
    let Some(dir) = process
        .identity()
        .and_then(|i| mapdata::game_dir(&i.exe).ok())
    else {
        return out;
    };
    let (Ok(nb), Ok(index)) = (reach::neighbours(&dir), mapdata::state_province_index(&dir)) else {
        return out;
    };
    let enemies = diplomacy_state::player_wars(process)
        .map(|w| w.enemies)
        .unwrap_or_default();
    let mut state_of: HashMap<i32, i32> = HashMap::new();
    for (s, ps) in index.iter() {
        for p in ps {
            state_of.insert(*p, *s);
        }
    }
    let Ok(at) = ui::read(process, armies::division_provinces) else {
        return out;
    };
    let ports = std::collections::BTreeSet::new();
    ui::read(process, |r, i| {
        let mut out = std::collections::BTreeMap::new();
        let (own, passage) = diplomacy_state::passage_tags(r, i)?;
        let mut tags: HashMap<i32, String> = HashMap::new();
        let mut cache: HashMap<i32, Option<String>> = HashMap::new();
        let mut controller = |p: i32| -> Option<String> {
            if let Some(c) = cache.get(&p) {
                return c.clone();
            }
            let c = states::province_controller_id(r, i, p)
                .ok()
                .flatten()
                .and_then(|t| {
                    if let Some(n) = tags.get(&t) {
                        return Some(n.clone());
                    }
                    let n = states::tag_name(r, i, t).ok()?;
                    tags.insert(t, n.clone());
                    Some(n)
                });
            cache.insert(p, c.clone());
            c
        };
        let w = reach::World {
            neighbours: &nb,
            own: &own,
            passage: &passage,
            ports: &ports,
            state_of: &state_of,
        };
        for a in armies {
            let Ok(ids) = armies::army_division_ids(r, i, a) else {
                continue;
            };
            let standing: Vec<i32> = ids.iter().filter_map(|d| at.get(d).copied().flatten()).collect();
            let rows = reach::front_states_from(&standing, &w, &index, &enemies, &mut controller);
            out.insert(
                a.clone(),
                rows.into_iter()
                    .take(5)
                    .map(|(s, c, o, n)| json!({"state_id": s, "controller": c, "borders": o, "divisions": n}))
                    .collect(),
            );
        }
        Ok(out)
    })
    .unwrap_or(out)
}

/// live F36: `army_cannot_reach` when no division of `army` reaches `state` over own and passage ground (reach.rs),
/// with the reach row and the own states bordering the state's controller the army can reach, nearest first. None
/// (no refusal) when the army has no placed division or a read fails.
fn front_reach_refusal(process: &dyn Process, army: &str, state: i32) -> Option<Error> {
    use std::collections::HashMap;
    let dir = mapdata::game_dir(&process.identity()?.exe).ok()?;
    let nb = reach::neighbours(&dir).ok()?;
    let index = mapdata::state_province_index(&dir).ok()?;
    let provinces = index.get(&state)?.clone();
    let (enemy, _) = front_plan::state_controller(process, &dir, state).ok()??;
    let ids = ui::read(process, |r, i| armies::army_division_ids(r, i, army)).ok()?;
    let at = ui::read(process, armies::division_provinces).ok()?;
    let divs: Vec<(String, Option<i32>)> = ids
        .iter()
        .map(|d| (d.clone(), at.get(d).copied().flatten()))
        .collect();
    let start: Vec<i32> = divs.iter().filter_map(|d| d.1).collect();
    if start.is_empty() {
        return None;
    }
    let pos = mapdata::positions(&dir).ok()?;
    let goal: Vec<(f64, f64)> = provinces
        .iter()
        .filter_map(|p| pos.get(p).copied())
        .collect();
    let far = |p: i32| {
        pos.get(&p).map_or(f64::MAX, |q| {
            goal.iter()
                .map(|g| (g.0 - q.0).hypot(g.1 - q.1))
                .fold(f64::MAX, f64::min)
        })
    };
    let mut state_of: HashMap<i32, i32> = HashMap::new();
    for (s, ps) in index.iter() {
        for p in ps {
            state_of.insert(*p, *s);
        }
    }
    let ports = std::collections::BTreeSet::new();
    let army_row: Vec<reach::Army> = vec![(army.to_string(), divs)];
    ui::read(process, |r, i| {
        let (own, passage) = diplomacy_state::passage_tags(r, i)?;
        let mut tags: HashMap<i32, String> = HashMap::new();
        let mut cache: HashMap<i32, Option<String>> = HashMap::new();
        // review 1210 S2-6: a controller read that fails is not impassable ground: it voids the refusal
        let faulted = std::cell::Cell::new(false);
        let mut controller = |p: i32| -> Option<String> {
            if let Some(c) = cache.get(&p) {
                return c.clone();
            }
            let c = states::province_controller_id(r, i, p)
                .map_err(|_| faulted.set(true))
                .ok()
                .flatten()
                .and_then(|t| {
                    if let Some(n) = tags.get(&t) {
                        return Some(n.clone());
                    }
                    let n = states::tag_name(r, i, t).ok()?;
                    tags.insert(t, n.clone());
                    Some(n)
                });
            cache.insert(p, c.clone());
            c
        };
        let w = reach::World {
            neighbours: &nb,
            own: &own,
            passage: &passage,
            ports: &ports,
            state_of: &state_of,
        };
        let row = reach::reach_one(
            &reach::Target {
                state,
                provinces: &provinces,
            },
            &army_row,
            &w,
            &mut controller,
        );
        if row["armies"][0]["reachable_count"].as_u64().unwrap_or(0) > 0 {
            return Ok(None);
        }
        let near =
            reach::reachable_border_states(&start, &w, &enemy, &state_of, &far, 5, &mut controller);
        if faulted.get() {
            return Ok(None);
        }
        Ok(Some(cannot_reach_error(army, state, &enemy, &near, row)))
    })
    .ok()
    .flatten()
}

/// live F36: province steps over own and passage ground from every province to `objective` (reach.rs); None when
/// a read fails.
fn land_distances(
    process: &dyn Process,
    dir: &std::path::Path,
    objective: &[i32],
) -> Option<std::collections::HashMap<i32, u32>> {
    let nb = reach::neighbours(dir).ok()?;
    let goal: std::collections::BTreeSet<i32> = objective.iter().copied().collect();
    ui::read(process, |r, i| {
        let (own, passage) = diplomacy_state::passage_tags(r, i)?;
        let mut tags: std::collections::HashMap<i32, String> = std::collections::HashMap::new();
        let mut pass = |p: i32| {
            let Some(t) = states::province_controller_id(r, i, p).ok().flatten() else {
                return false;
            };
            let name = match tags.get(&t) {
                Some(n) => n.clone(),
                None => match states::tag_name(r, i, t) {
                    Ok(n) => {
                        tags.insert(t, n.clone());
                        n
                    }
                    Err(_) => return false,
                },
            };
            name == own || passage.contains(&name)
        };
        Ok(reach::distances(&goal, &nb, &mut pass)
            .into_iter()
            .map(|(p, (d, _))| (p, d))
            .collect())
    })
    .ok()
}

/// live F25 (pure): with two or more front parts in the plan read back, the front whose line province lies nearest the
/// objective line (None with one front or none: the module's single top order decides, as before).
/// live F36: a front that touches the objective over own ground (`land`: steps from each province to the
/// objective over own and passage ground) is preferred over one nearer on the map; among those the fewest steps.
fn nearest_front(
    plan: &Value,
    objective: &[i32],
    at: impl Fn(i32) -> Option<(f64, f64)>,
    land: Option<&std::collections::HashMap<i32, u32>>,
) -> Option<i32> {
    let goal: Vec<(f64, f64)> = objective.iter().filter_map(|&p| at(p)).collect();
    let fronts: Vec<(i32, Vec<i32>)> = plan
        .as_array()
        .or_else(|| plan["plan"].as_array())
        .into_iter()
        .flatten()
        .filter(|o| o["kind"] == "front")
        .filter_map(|o| {
            let ids = o["line"]["ids"]
                .as_array()?
                .iter()
                .filter_map(|v| v.as_i64().map(|v| v as i32))
                .collect();
            Some((o["id"].as_i64()? as i32, ids))
        })
        .collect();
    if fronts.len() < 2 || goal.is_empty() {
        return None;
    }
    let dist = |ids: &[i32]| {
        ids.iter()
            .filter_map(|&p| at(p))
            .flat_map(|q| {
                goal.iter()
                    .map(move |g| (g.0 - q.0).powi(2) + (g.1 - q.1).powi(2))
            })
            .fold(f64::INFINITY, f64::min)
    };
    let steps = |ids: &[i32]| -> Option<u32> {
        let land = land?;
        ids.iter().filter_map(|p| land.get(p).copied()).min()
    };
    if let Some((id, _, _)) = fronts
        .iter()
        .filter_map(|(id, ids)| Some((*id, steps(ids)?, dist(ids))))
        .min_by(|a, b| a.1.cmp(&b.1).then(a.2.total_cmp(&b.2)))
    {
        return Some(id);
    }
    fronts
        .iter()
        .map(|(id, ids)| (*id, dist(ids)))
        .filter(|(_, d)| d.is_finite())
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id)
}

/// live probe 13+ (pure): `hoi4_time` without paused and speed is a plain read of the clock.
fn time_is_read(args: &Value) -> bool {
    args.get("paused").is_none() && args.get("speed").is_none()
}

/// live F17 (pure): one plan order is deleted only in process; the click path is refused before any input.
fn delete_route_required(in_process: bool) -> Result<()> {
    if in_process {
        Ok(())
    } else {
        Err(Error::new(
            "capability_unavailable",
            "deleting one battle-plan order needs the in-process backend (HOI4_BACKEND=inprocess, family orders): \
             the delete tool's clicks did not remove the order in the game; nothing was clicked (clear_orders deletes all)",
        ))
    }
}

/// A delete names an order of the army's plan as it reads now (pure): otherwise invalid_arguments, nothing posted.
fn delete_target(ids: &[i32], army: &str, order: i32) -> Result<()> {
    if ids.contains(&order) {
        Ok(())
    } else {
        Err(Error::new(
            "invalid_arguments",
            format!("order {order} is not in {army}'s plan (its orders: {ids:?})"),
        ))
    }
}

/// What a delete reply means (pure): posted, refused by the game, or the module's own refusal (GUI decides).
fn delete_outcome(reply: Value) -> Result<Option<Value>> {
    if inproc::game_refused(&reply) {
        return Err(inproc::refused_error("delete order"));
    }
    Ok(inproc::all_posted(&reply).then_some(reply))
}

/// bridge c9 slice 3: the front a state alone names, as the front tool offers it there: the own border (only the
/// `segment` own states when given) against the state's controller, along that state only. None (the drag decides)
/// when the map or the state's control is unreadable or the state is the player's own.
fn front_by_state(
    process: &dyn Process,
    state: i32,
    segment: Option<&[i32]>,
) -> Option<FrontStated> {
    let dir = mapdata::game_dir(&process.identity()?.exe).ok()?;
    let (controller, player) = front_plan::state_controller(process, &dir, state).ok()??;
    front_for_state(state, &controller, &player, segment)
}

/// The stated front of `front_by_state` from the state's controller (pure).
fn front_for_state(
    state: i32,
    controller: &str,
    player: &str,
    segment: Option<&[i32]>,
) -> Option<FrontStated> {
    // live F16 S2: a plan root binds to the whole front section, so a from_state stretch came back as the
    // section's line over two states (fs/s2b.json); a stretch is the drag's (the right-button drag draws that piece)
    if controller == player || controller.is_empty() || segment.is_some() {
        return None;
    }
    Some(FrontStated {
        provinces: None,
        against: Some((vec![controller.to_string()], None)),
        host: None,
        facing: Some(state),
        parent: None,
        replace: None,
        split_by_army: false,
    })
}

fn front_stated(args: &serde_json::Map<String, Value>) -> Result<Option<FrontStated>> {
    let ints = |k: &str, lo: i64, hi: i64, max: usize| -> Result<Option<Vec<i32>>> {
        match args.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Array(a)) if !a.is_empty() && a.len() <= max => a
                .iter()
                .map(|v| {
                    v.as_i64()
                        .filter(|x| (lo..=hi).contains(x))
                        .map(|x| x as i32)
                        .ok_or_else(|| {
                            Error::new("invalid_arguments", format!("{k}: integers {lo}..{hi}"))
                        })
                })
                .collect::<Result<Vec<_>>>()
                .map(Some),
            _ => Err(Error::new(
                "invalid_arguments",
                format!("{k}: 1..{max} integers"),
            )),
        }
    };
    let one = |k: &str| -> Result<Option<i32>> {
        match args.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v
                .as_i64()
                .filter(|x| (1..=i64::from(i32::MAX)).contains(x))
                .map(|x| Some(x as i32))
                .ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        format!("{k} must be a positive order id"),
                    )
                }),
        }
    };
    let provinces = ints("provinces", 1, 99_999, 1024)?;
    let own_states = ints("own_states", 1, 4095, 64)?;
    // a country created in the game as the readers print it (`?<index>`, the Spanish Republic) too
    let tag = |v: &Value| -> Option<String> {
        v.as_str()
            .filter(|t| {
                (t.len() == 3 && t.chars().all(|c| c.is_ascii_alphanumeric()))
                    || volunteers::valid_tag(t) && t.starts_with('?')
            })
            .map(str::to_ascii_uppercase)
    };
    let host = match args.get("host") {
        None | Some(Value::Null) => None,
        Some(v) => Some(tag(v).ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "host: a country tag (or ?<index> for a country created in the game)",
            )
        })?),
    };
    let against = match args.get("against") {
        None | Some(Value::Null) => None,
        Some(Value::Array(l)) if !l.is_empty() && l.len() <= 16 => {
            let mut tags = Vec::new();
            for v in l {
                let t = tag(v).ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "against: a three-letter country tag or a list of them",
                    )
                })?;
                if !tags.contains(&t) {
                    tags.push(t);
                }
            }
            Some(tags)
        }
        Some(v) => Some(vec![tag(v).ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "against: a three-letter country tag or a list of them",
            )
        })?]),
    };
    let parent = one("parent_order")?;
    let replace = one("replace_order")?;
    if provinces.is_some() && against.is_some() {
        return Err(Error::new(
            "invalid_arguments",
            "give provinces or against, not both",
        ));
    }
    if host.is_some() && against.is_none() {
        return Err(Error::new(
            "invalid_arguments",
            "host goes with against (the host's border against that country)",
        ));
    }
    if own_states.is_some() && against.is_none() {
        return Err(Error::new(
            "invalid_arguments",
            "own_states narrows against",
        ));
    }
    if (parent.is_some() || replace.is_some()) && provinces.is_none() && against.is_none() {
        return Err(Error::new(
            "invalid_arguments",
            "parent_order and replace_order need provinces or against",
        ));
    }
    if parent.is_some() && replace.is_some() {
        return Err(Error::new(
            "invalid_arguments",
            "give parent_order or replace_order, not both",
        ));
    }
    if provinces.is_none() && against.is_none() {
        return Ok(None);
    }
    let facing = host
        .as_ref()
        .and_then(|_| args.get("state_id"))
        .and_then(Value::as_i64)
        .map(|v| v as i32);
    Ok(Some(FrontStated {
        provinces,
        against: against.map(|t| (t, own_states)),
        host,
        facing,
        parent,
        replace,
        split_by_army: args
            .get("split_by_army")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }))
}

/// the offensive's exact target line through the module: a new spearhead (arrow plus its line) under
/// `parent` (default: the army's one top order), or the new path of an existing order (`replace`).
fn offensive_in_process(
    process: &dyn Process,
    ch: &mut inproc::Channel,
    army: &str,
    line: &[i32],
    parent: Option<i32>,
    replace: Option<i32>,
    spearhead: bool,
) -> Result<Value> {
    let group = ui::read(process, |r, i| armies::group_address(r, i, army))?;
    let nodes = inproc_orders::tree_nodes(&ch.orders_tree(group)?)?;
    let ids = inproc_orders::all_ids(&nodes);
    let req = match replace {
        Some(order) if ids.contains(&order) => {
            // an arrow's own path is the game's (re-derived from its front to its target line on every
            // change), so the new line goes to the arrow's target line, which the arrow then follows
            let to = inproc_orders::path_target(&nodes, order);
            inproc_orders::request("orders.set_path", group, to, line, None, None)?
        }
        Some(order) => {
            return Err(Error::new(
                "invalid_arguments",
                format!("order {order} is not in {army}'s plan"),
            ))
        }
        None => {
            let p = parent.or_else(|| inproc_orders::default_parent(&nodes)).ok_or_else(|| {
                Error::new(
                    "plan_parent_unknown",
                    format!("{army}'s plan has no single top order: name parent_order (one of {ids:?})"),
                )
            })?;
            if !ids.contains(&p) {
                return Err(Error::new(
                    "invalid_arguments",
                    format!("order {p} is not in {army}'s plan"),
                ));
            }
            if spearhead {
                inproc_orders::request2("orders2.spearhead", group, &[p as i64], line, &[], None)?
            } else {
                // the plain offensive: NewFront under the front (the arrow + its target line), the
                // front's free divisions handed over as the X stroke hands them
                inproc_orders::request("orders.new_front", group, p, line, None, None)?
            }
        }
    };
    let reply = ch.orders_post(req)?;
    if inproc::game_refused(&reply) {
        return Err(inproc::refused_error("offensive"));
    }
    if let Some(e) = inproc_orders::line_source_refusal(&reply) {
        return Err(e);
    }
    if !inproc::all_posted(&reply) {
        return Err(Error::new(
            "inproc_refused",
            format!(
                "the module did not post the offensive: {}",
                reply["reason"]
                    .as_str()
                    .or(reply["error"].as_str())
                    .unwrap_or("?")
            ),
        ));
    }
    Ok(reply)
}

/// one army-structure change through the module when the `units` family is usable (never under `auto`
/// before its live pass): Some(the module's reply) when every command was posted, None when the mouse path runs,
/// the typed refusal when the game's own check refused the change (the mouse would send the same refused order).
impl MacClock {
    /// `research_start`: through the controller (`Control` held) or, with `lane`, beside it on the module route only
    /// (order_lane.rs): an input step is then refused before it is sent.
    #[allow(unused_variables)]
    fn order_research_start(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        allowed(
            args,
            &["technology", "slot", "replace", "request_id", "lease_token"],
        )?;
        let replace = args
            .get("replace")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let key = string(args, "technology")?;
        if key.is_empty()
            || key.len() > 128
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(Error::new("invalid_arguments", "Invalid technology key"));
        }
        let slot = match args.get("slot") {
            // no slot named: the first empty one (or the one already holding it, for a retry)
            None | Some(Value::Null) if !replace => {
                research::default_slot(&research::assignments(process)?, key)?
            }
            given => given
                .and_then(Value::as_u64)
                .filter(|v| *v <= 15)
                .ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "slot must be 0..15 (it may be left out without replace: the first empty slot)",
                    )
                })? as usize,
        };
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let expected = guard.observe_context(process)?;
        let epoch = guard.epoch();
        let lease_end = authority.authorize(token, &epoch)?;
        let fence = action_fence::Fence {
            process,
            epoch: &epoch,
            expected: &expected,
            authority,
            token,
            until: (Instant::now() + Duration::from_secs(12)).min(lease_end),
            stop: None,
        };
        let check_input = || {
            if lane {
                return Err(order_lane::needs_input());
            }
            fence.input_check()
        };
        let bounded_keys = self.keys.guarded(&fence, &check_input)?;
        let process: &dyn Process = &fence;
        let action = json!({"kind":"research_start","technology":key,"slot":slot});
        let before = research::assignments(process)?;
        // in process (family `research`): SetResearch(own tag, the template, the slot) after the
        // game's own check; the template from the game's technology database, no view opened
        let mut research_route = if actions.receipt_exists(id) {
            None
        } else {
            inproc::route("research")
        };
        if actions.receipt_exists(id) {
            // A retry only settles or replays its receipt; it never refuses on new state.
        } else {
            research::check(&before, key, slot, replace)?;
            if research_route.is_none() {
                bounded_keys.preflight()?;
            }
        }
        let had_research_route = research_route.is_some();
        let mut research_reply = None;
        let keys = &bounded_keys;
        let mut settle = || {
            let now = research::assignments(process)?;
            let detail = json!({"slots":now.slots});
            Ok(
                match research::settle(&before.slots, &now.slots, slot, key) {
                    research::Settled::Reached => journal::Outcome::Reached(detail),
                    research::Settled::Unchanged => journal::Outcome::Unchanged(detail),
                    research::Settled::Unknown => journal::Outcome::Unknown,
                },
            )
        };
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            research_reply = module_in_process(&mut research_route, |ch| {
                let template =
                    ui::read(process, |r, i| crate::research::template_address(r, i, key))?;
                let metas = process
                    .identity()
                    .and_then(|i| game_content(&i.exe).ok())
                    .and_then(|found| crate::tech_tree::metas(&found.content).ok());
                let exclusive = inproc_research::in_exclusive_pair(metas.as_ref(), key);
                Ok(inproc_research::start(ch, template, slot, exclusive))
            })?;
            if research_reply.is_some() {
                return Ok(());
            }
            if had_research_route {
                keys.preflight()?;
            }
            research::start(process, keys, key, slot)
        };
        let receipt = actions.execute_with(id, &epoch, action, &mut settle, &mut dispatch, true)?;
        Ok(with_inproc(receipt, research_reply))
    }

    /// `production`: through the controller (`Control` held) or, with `lane`, beside it on the module route only
    /// (order_lane.rs): an input step is then refused before it is sent.
    #[allow(unused_variables)]
    fn order_production(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        let adding = name == "hoi4_production_add";
        if adding {
            allowed(
                args,
                &[
                    "equipment",
                    "factories",
                    "design",
                    "organization",
                    "bulk",
                    "request_id",
                    "lease_token",
                ],
            )?;
            refuse_unbuilt_args(name, args)?;
        } else {
            allowed(
                args,
                &[
                    "line",
                    "equipment",
                    "factories",
                    "bulk",
                    "request_id",
                    "lease_token",
                ],
            )?;
        }
        let chords = args.get("bulk").and_then(Value::as_bool).unwrap_or(false);
        let key = string(args, "equipment")?;
        if key.is_empty()
            || key.len() > 128
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(Error::new("invalid_arguments", "Invalid equipment key"));
        }
        // A base key (infantry_equipment) names the newest own variant type of it
        // (infantry_equipment_2) when the exact key has no own design.
        let resolved;
        let key = if adding && !key.ends_with(|c: char| c.is_ascii_digit()) {
            let all = designs::read_all(process).unwrap_or_default();
            let exact = all.iter().any(|d| d.variant.type_key == key);
            let newest = all
                .iter()
                .filter(|d| !d.variant.obsolete)
                .filter_map(|d| {
                    let rest = d.variant.type_key.strip_prefix(key)?.strip_prefix('_')?;
                    rest.parse::<u32>()
                        .ok()
                        .map(|n| (n, d.variant.type_key.clone()))
                })
                .max();
            match (exact, newest) {
                (false, Some((_, k))) => {
                    resolved = k;
                    resolved.as_str()
                }
                _ => key,
            }
        } else {
            key
        };
        let factories = args
            .get("factories")
            .and_then(Value::as_i64)
            .filter(|v| (i64::from(adding)..=150).contains(v))
            .ok_or_else(|| Error::new("invalid_arguments", "factories out of range"))?
            as i32;
        let design = match args.get("design") {
            None => None,
            Some(v) if adding => Some(design_arg(process, v)?),
            Some(_) => {
                return Err(Error::new(
                    "invalid_arguments",
                    "design applies to adding a line",
                ))
            }
        };
        let index = if adding {
            None
        } else {
            Some(
                args.get("line")
                    .and_then(Value::as_u64)
                    .filter(|v| *v < 2048)
                    .ok_or_else(|| Error::new("invalid_arguments", "line must be 0..2047"))?
                    as usize,
            )
        };
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let expected = guard.observe_context(process)?;
        let epoch = guard.epoch();
        let lease_end = authority.authorize(token, &epoch)?;
        let fence = action_fence::Fence {
            process,
            epoch: &epoch,
            expected: &expected,
            authority,
            token,
            until: (Instant::now() + Duration::from_secs(12)).min(lease_end),
            stop: None,
        };
        let check_input = || {
            if lane {
                return Err(order_lane::needs_input());
            }
            fence.input_check()
        };
        let bounded_keys = self.keys.guarded(&fence, &check_input)?;
        let process: &dyn Process = &fence;
        let action = if design.is_some() {
            json!({"kind":name.trim_start_matches("hoi4_"),"equipment":key,"factories":factories,"line":index,"design":design})
        } else {
            json!({"kind":name.trim_start_matches("hoi4_"),"equipment":key,"factories":factories,"line":index})
        };
        let before = production::lines(process)?;
        let retry = actions.receipt_exists(id);
        if !retry {
            if let Some(wanted) = design {
                design_edit::check_production_design(&designs::read_all(process)?, wanted, key)?;
            }
            if let Some(index) = index {
                if before.get(index).and_then(|l| l.key.as_deref()) != Some(key) {
                    return Err(Error::new(
                        "invalid_target",
                        "No own line with this index and equipment",
                    ));
                }
            }
        }
        // The in-process backend (HOI4_BACKEND): setting a line's factories is one command through the game's
        // own command path; no input, no focus. Adding a line stays on the GUI (not in the families yet).
        // a new line with no design named, of equipment the country holds exactly one usable design of (trains,
        // trucks, support equipment): that design is the selection window's only row, so the module can add it
        // (tools 149, w129a: 30 train and equipment lines added by mouse in war turns, 2.1 s each)
        let sole_design = match (index, design, retry) {
            (None, None, false) => {
                let all = designs::read_all(process)?;
                let mut usable = all.iter().filter(|d| {
                    d.variant.type_key == key && !d.variant.obsolete && d.variant.address != 0
                });
                match (usable.next(), usable.next()) {
                    (Some(d), None) => Some(d.variant.address),
                    _ => None,
                }
            }
            _ => None,
        };
        let mut inproc_route = match index {
            Some(_) if !retry => inproc::route("production"),
            // a NEW line (family production2): AddProductionLine(own tag, the named design, no
            // organisation), then the factories through the production family; only with an explicit design
            // or the only usable one (with several the GUI picks the selection window's first design, an order
            // the reads do not hold)
            None if !retry && (design.is_some() || sole_design.is_some()) => {
                inproc::route("production2")
                    .filter(|ch| inproc::family_usable(&ch.hello, "production", inproc::mode()))
            }
            _ => None,
        };
        let add_variant = match (index, design, inproc_route.is_some()) {
            (None, Some(wanted), true) => designs::read_all(process)?
                .iter()
                .find(|d| d.variant.id == wanted && d.variant.address != 0)
                .map(|d| d.variant.address),
            (None, None, true) => sole_design,
            _ => None,
        };
        if index.is_none() && add_variant.is_none() {
            inproc_route = None;
        }
        if !retry && inproc_route.is_none() {
            bounded_keys.preflight()?;
        }
        let keys = &bounded_keys;
        // an order posted in process runs on the game's next frame: a read in the same
        // millisecond still shows the old line (s7n: a line closed in process read
        // back unchanged 4 ms later, NotApplied, and the balance rested two game days with 27
        // factories idle). Unchanged counts only after IPC_SETTLE.
        let ipc_posted: std::cell::Cell<Option<std::time::Instant>> = std::cell::Cell::new(None);
        let ipc_early = || {
            ipc_posted
                .get()
                .is_some_and(|t| t.elapsed() < inproc::IPC_SETTLE)
        };
        let mut settle = || {
            let now = production::lines(process)?;
            // the lines of this equipment (by place and handle) and the list's length: a
            // receipt that listed every line outgrew its record at ~380 lines (bu161c)
            let detail = json!({"line_count": now.len(), "lines": now.iter().enumerate()
                .filter(|(_, l)| l.key.as_deref() == Some(key))
                .map(|(i, l)| json!({"index": i, "handle": l.handle, "equipment": l.key, "factories": l.requested}))
                .collect::<Vec<_>>()});
            let with_key: Vec<_> = now
                .iter()
                .filter(|l| l.key.as_deref() == Some(key))
                .collect();
            if retry {
                // No pre-dispatch snapshot: settle only from what is observable now.
                return Ok(if with_key.iter().any(|l| l.requested == factories) {
                    journal::Outcome::Reached(detail)
                } else if index.is_some() || !with_key.is_empty() {
                    journal::Outcome::Diverged(detail)
                } else {
                    journal::Outcome::Unchanged(detail)
                });
            }
            Ok(match index {
                None => {
                    let added: Vec<_> = now
                        .iter()
                        .filter(|l| !before.iter().any(|b| b.handle == l.handle))
                        .collect();
                    let design_ok = match design {
                        None => true,
                        Some(wanted) => designs::read_all(process)?.iter().any(|d| {
                            d.variant.id == wanted
                                && d.lines
                                    .iter()
                                    .any(|(h, _)| added.iter().any(|l| l.handle == *h))
                        }),
                    };
                    if design_ok
                        && added
                            .iter()
                            .any(|l| l.key.as_deref() == Some(key) && l.requested == factories)
                    {
                        journal::Outcome::Reached(detail)
                    } else if added.is_empty() && ipc_early() {
                        journal::Outcome::Unknown
                    } else if added.is_empty() {
                        journal::Outcome::Unchanged(detail)
                    } else {
                        journal::Outcome::Diverged(detail)
                    }
                }
                Some(index) => {
                    let line = &before[index];
                    readback::line_factories(
                        now.iter()
                            .find(|l| l.handle == line.handle)
                            .map(|l| l.requested),
                        factories,
                        line.requested,
                        ipc_early(),
                        detail,
                    )
                }
            })
        };
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            if let (None, Some(variant), Some(ch)) = (index, add_variant, inproc_route.as_mut()) {
                let known: Vec<u64> = before.iter().map(|l| l.handle).collect();
                let mut new_line = || {
                    production::lines(process).ok().and_then(|now| {
                        now.into_iter()
                            .find(|l| !known.contains(&l.handle) && l.key.as_deref() == Some(key))
                            .map(|l| (l.address, l.requested))
                    })
                };
                match inproc::add_line(ch, variant, factories, &mut new_line) {
                    inproc::Routed::Done(_) => {
                        ipc_posted.set(Some(std::time::Instant::now()));
                        return Ok(());
                    }
                    inproc::Routed::Refused(what) => return Err(inproc::refused_error(&what)),
                    inproc::Routed::Gui => bounded_keys.preflight()?,
                }
            }
            if let (Some(index), Some(ch)) = (index, inproc_route.as_mut()) {
                let line = &before[index];
                match inproc::production_op(line.requested, factories) {
                    None => return Ok(()),
                    Some((op, delta)) => {
                        let vals = if delta == 0 { vec![] } else { vec![delta] };
                        match ch.post(op, &[line.address], &vals, None, None) {
                            Ok(reply) if inproc::all_posted(&reply) => {
                                ipc_posted.set(Some(std::time::Instant::now()));
                                return Ok(());
                            }
                            // the game's own check refused it: that is the answer (the GUI's
                            // buttons post the same refused command)
                            Ok(reply) if inproc::game_refused(&reply) => {
                                return Err(inproc::refused_error(&format!(
                                    "{key} line to {factories} factories"
                                )))
                            }
                            // not run or refused by the module: the GUI path decides, in this same call
                            Ok(_) | Err(_) => bounded_keys.preflight()?,
                        }
                    }
                }
            }
            match index {
                None => production::add(process, keys, key, factories, design, chords),
                Some(index) => production::set(process, keys, index, key, factories, chords),
            }
        };
        let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
        Ok(json!({"receipt":receipt}))
    }

    /// `event_choose`: through the controller (`Control` held) or, with `lane`, beside it on the module route only
    /// (order_lane.rs): an input step is then refused before it is sent.
    #[allow(unused_variables)]
    fn order_event_choose(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        // the module lane: any input refused before it is sent (the call then goes through the controller)
        let lane_refuse = || Err(order_lane::needs_input());
        let lane_keys;
        let own_keys: &dyn GameInput = if lane {
            lane_keys = self.keys.guarded(process, &lane_refuse)?;
            &*lane_keys
        } else {
            &*self.keys
        };
        allowed(args, &["event", "option", "request_id", "lease_token"])?;
        let event = string(args, "event")?;
        if event.is_empty() || event.len() > 128 || event.chars().any(char::is_control) {
            return Err(Error::new("invalid_arguments", "Invalid event id"));
        }
        let option = match args.get("option") {
            // a key ("germany.14.a"), its letter or the shown text: looked up in the open event
            Some(Value::String(wanted)) => {
                events::option_index(&events::list(process)?, event, wanted)?
            }
            other => other
                .and_then(Value::as_u64)
                .filter(|v| *v < 8)
                .ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "option must be 0..7 or the option's key from hoi4_events option_keys",
                    )
                })? as usize,
        };
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let epoch = guard.observe(process)?.epoch;
        authority.authorize(token, &epoch)?;
        let retry = actions.receipt_exists(id);
        // the answer in process (family `events`), the mouse path as the fallback
        let mut events_route = inproc::route("events");
        let had_route = events_route.is_some();
        if !retry {
            if !events::is_open(process, event)? {
                return Err(Error::new(
                    "invalid_target",
                    format!("Event {event} is not open"),
                ));
            }
            if !had_route {
                own_keys.preflight()?;
            }
        }
        let action = json!({"kind":"event_choose","event":event,"option":option});
        let keys = own_keys;
        let mut settle = || {
            let open = events::is_open(process, event)?;
            let detail = json!({"event":event,"open":open});
            Ok(if !open {
                journal::Outcome::Reached(detail)
            } else if retry {
                journal::Outcome::Diverged(detail)
            } else {
                journal::Outcome::Unchanged(detail)
            })
        };
        let mut events_reply = None;
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            // the window's own option click as one command: the window and its shown option count from the
            // events read, the option by its shown place; the module checks the rest with the game's code
            events_reply = module_in_process(&mut events_route, |ch| {
                Ok(match events::window_of(process, event)? {
                    Some((window, count)) => inproc_events::answer(ch, window, option, count)?,
                    None => inproc::Routed::Gui,
                })
            })?;
            if events_reply.is_some() {
                return Ok(());
            }
            if had_route {
                keys.preflight()?;
            }
            events::choose(process, keys, event, option)
        };
        let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
        Ok(with_inproc(receipt, events_reply))
    }

    /// `decision_take`: through the controller (`Control` held) or, with `lane`, beside it on the module route only
    /// (order_lane.rs): an input step is then refused before it is sent.
    #[allow(unused_variables)]
    fn order_decision_take(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        // the module lane: any input refused before it is sent (the call then goes through the controller)
        let lane_refuse = || Err(order_lane::needs_input());
        let lane_keys;
        let own_keys: &dyn GameInput = if lane {
            lane_keys = self.keys.guarded(process, &lane_refuse)?;
            &*lane_keys
        } else {
            &*self.keys
        };
        allowed(args, &["decision", "target", "request_id", "lease_token"])?;
        let key = string(args, "decision")?;
        let target = match args.get("target") {
            None => None,
            Some(v) => Some(
                v.as_str()
                    .filter(|s| !s.trim().is_empty() && s.len() <= 96)
                    .ok_or_else(|| {
                        Error::new(
                            "invalid_arguments",
                            "target must be the target's name as the row shows it",
                        )
                    })?,
            ),
        };
        if key.is_empty()
            || key.len() > 128
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(Error::new("invalid_arguments", "Invalid decision key"));
        }
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let epoch = guard.observe(process)?.epoch;
        authority.authorize(token, &epoch)?;
        // the module's own list gives the decision object without the panel (an untargeted decision): no input
        let module_list = target
            .is_none()
            .then(inproc_decisions::channel)
            .flatten()
            .and_then(|mut ch| inproc_decisions::read(&mut ch).ok());
        let module_ptr = module_list
            .as_ref()
            .and_then(|r| inproc_decisions::pointer(r, key));
        if !actions.receipt_exists(id) && module_ptr.is_none() {
            own_keys.preflight()?;
        }
        let action = json!({"kind":"decision_take","decision":key,"target":target});
        let keys = own_keys;
        let pp_before = decisions::political_power(process)?;
        let retry = actions.receipt_exists(id);
        // The dispatch's own same-attempt proof (PP spent, timer or entry gone) decides:
        // political power rises on its own, so a later read cannot disprove it.
        let verified = std::cell::Cell::new(false);
        let via_module = std::cell::Cell::new(false);
        let mut settle = || {
            // after a module post: the module's own read of the status (in effect, running, cooldown)
            let module_now = via_module
                .get()
                .then(inproc_decisions::channel)
                .flatten()
                .and_then(|mut ch| inproc_decisions::read(&mut ch).ok());
            let rows = match &module_now {
                Some(reply) => reply["decisions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|d| d["key"] == key)
                    .map(|d| {
                        json!({"decision":key,"active_timer":d["running"],"in_effect":d["taken"],
                        "cooldown":d["cooldown"],"enabled":d["enabled"]})
                    })
                    .collect(),
                None => decisions::state(process)?,
            };
            let mine: Vec<_> = rows.iter().filter(|r| r["decision"] == key).collect();
            let pp = decisions::political_power(process)?;
            let detail = json!({"decision_rows":mine,"political_power_raw":pp});
            let timer = mine.iter().any(|r| {
                r["active_timer"] == true
                    || r["in_effect"] == true
                    || r["cooldown"].as_i64().is_some_and(|c| c >= 0)
            });
            Ok(if retry {
                // No pre-dispatch evidence: report what is observable.
                if timer {
                    journal::Outcome::Reached(detail)
                } else {
                    journal::Outcome::Diverged(detail)
                }
            } else {
                settle::decision(
                    verified.get(),
                    timer,
                    pp_before as i64,
                    pp as i64,
                    decisions::cost(process, key).map(|c| (c * decisions::PP_UNITS).round() as i64),
                )
                .outcome(detail)
            })
        };
        // the decision in process (family `decisions`): the panel's row gives the decision object
        let mut decisions_route = inproc::route("decisions");
        let mut decisions_reply = None;
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            if let Some((decision, _)) = module_ptr {
                // the game's own check decides (a refusal is the answer); nothing else is tried
                decisions_reply = module_in_process(&mut decisions_route, |ch| {
                    Ok(inproc_picks::decision(ch, decision))
                })?;
                if decisions_reply.is_some() {
                    via_module.set(true);
                    verified.set(true);
                    return Ok(());
                }
                own_keys.preflight()?;
            }
            let mut post = |decision: u64| -> Result<bool> {
                decisions_reply = module_in_process(&mut decisions_route, |ch| {
                    Ok(inproc_picks::decision(ch, decision))
                })?;
                Ok(decisions_reply.is_some())
            };
            decisions::take(process, keys, key, target, &mut post)?;
            verified.set(true);
            Ok(())
        };
        let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
        Ok(with_inproc(receipt, decisions_reply))
    }

    /// `construction_add`: through the controller (`Control` held) or, with `lane`, beside it on the module route only
    /// (order_lane.rs): an input step is then refused before it is sent.
    #[allow(unused_variables)]
    fn order_construction_add(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        // the module lane: any input refused before it is sent (the call then goes through the controller)
        let lane_refuse = || Err(order_lane::needs_input());
        let lane_keys;
        let own_keys: &dyn GameInput = if lane {
            lane_keys = self.keys.guarded(process, &lane_refuse)?;
            &*lane_keys
        } else {
            &*self.keys
        };
        allowed(
            args,
            &[
                "building",
                "state_id",
                "province_id",
                "count",
                "fill",
                "bulk",
                "request_id",
                "lease_token",
            ],
        )?;
        let key = string(args, "building")?;
        // fill (with bulk): the state's free slots for the building in one Shift+Click
        let fill = args.get("bulk").and_then(Value::as_bool).unwrap_or(false)
            && args.get("fill").and_then(Value::as_bool).unwrap_or(false);
        let province =
            match args.get("province_id") {
                None => None,
                Some(v) => Some(v.as_i64().filter(|v| (1..100_000).contains(v)).ok_or_else(
                    || Error::new("invalid_arguments", "province_id must be 1..99999"),
                )? as i32),
            };
        if key.is_empty()
            || key.len() > 64
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(Error::new("invalid_arguments", "Invalid building key"));
        }
        let state = args
            .get("state_id")
            .and_then(Value::as_i64)
            .filter(|v| (1..4096).contains(v))
            .ok_or_else(|| Error::new("invalid_arguments", "state_id must be 1..4095"))?
            as i32;
        let count = args
            .get("count")
            .map(|v| v.as_i64().filter(|v| (1..=10).contains(v)))
            .unwrap_or(Some(1))
            .ok_or_else(|| Error::new("invalid_arguments", "count must be 1..10"))?;
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let epoch = guard.observe(process)?.epoch;
        authority.authorize(token, &epoch)?;
        let action = json!({"kind":"construction_add","building":key,"state_id":state,"province_id":province,"count":count});
        let start = construction::queued(process, key, state)?;
        let retry = actions.receipt_exists(id);
        // in process (family `construction`): the map click's own command, one per click, the building
        // reference as the game builds it (a province building on the named province, a state building in the
        // state); Shift's fill and a province building without a province stay on the mouse
        let mut build_route = if retry || fill {
            None
        } else {
            inproc::route("construction")
        };
        let placement = match build_route {
            Some(_) => ui::read(process, |r, i| {
                crate::construction::template_placement(r, i, key)
            })
            .ok(),
            None => None,
        };
        let on_province = placement.is_some_and(|(_, p)| p);
        let template = placement
            .filter(|(_, p)| !*p || province.is_some())
            .map(|(t, _)| t);
        if template.is_none() {
            build_route = None;
        }
        let in_process = build_route.is_some();
        let location = if on_province {
            province.unwrap_or(0)
        } else {
            state
        };
        if !retry && !in_process {
            own_keys.preflight()?;
        }
        let keys = own_keys;
        // a command posted in process runs on the game's next frame: an unchanged queue counts only after IPC_SETTLE
        let ipc_posted: std::cell::Cell<Option<Instant>> = std::cell::Cell::new(None);
        // The pre-input amount is stored in the intent, so a retry settles against it.
        let mut settle = |baseline: &Value| {
            let original = baseline.as_i64().unwrap_or(start);
            let now = construction::queued(process, key, state)?;
            let detail = json!({"building":key,"state_id":state,"queued_in_state":now,"queued_before":original});
            let early = ipc_posted
                .get()
                .is_some_and(|t| t.elapsed() < inproc::IPC_SETTLE);
            if early && now < original + count {
                return Ok(journal::Outcome::Unknown);
            }
            Ok(settle::queue_growth(original, now, count).outcome(detail))
        };
        let mut build_reply = None;
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            if let Some(t) = template {
                build_reply = module_in_process(&mut build_route, |ch| {
                    Ok(inproc_construction::add(
                        ch,
                        t,
                        location,
                        on_province,
                        count,
                    ))
                })?;
                if build_reply.is_some() {
                    ipc_posted.set(Some(Instant::now()));
                    return Ok(());
                }
                keys.preflight()?;
            }
            construction::add(process, keys, key, state, count, province, fill)
        };
        let receipt = actions.execute_baselined(
            id,
            &epoch,
            action,
            json!(start),
            &mut settle,
            &mut dispatch,
        )?;
        Ok(with_inproc(receipt, build_reply))
    }
}

fn module_in_process(
    route: &mut Option<inproc::Channel>,
    f: impl FnOnce(&mut inproc::Channel) -> Result<inproc::Routed>,
) -> Result<Option<Value>> {
    let Some(ch) = route.as_mut() else {
        return Ok(None);
    };
    match f(ch)? {
        inproc::Routed::Done(v) => Ok(Some(v)),
        inproc::Routed::Refused(what) => Err(inproc::refused_error(&what)),
        inproc::Routed::Gui => Ok(None),
    }
}

/// The verdict of an in-process training order from its own read-back: the lines of its queue
/// before and after. Lines added close it as reached (the game's own check may have stopped it
/// short: the lines taken are the order done, with the reason); none added: unchanged.
fn inproc_train_outcome(
    template: &str,
    queued: usize,
    before: i64,
    after: i64,
    count: usize,
    short: Option<(i64, String)>,
) -> journal::Outcome {
    let added = (after - before).max(0);
    let mut detail = json!({"template": template, "queued_lines": queued, "added_lines": added,
        "lines_before": before, "lines_after": after, "asked": count, "readback": "in-process: the queue's lines before and after"});
    if added < count as i64 {
        detail["short"] = json!(count as i64 - added);
        if let Some((_, why)) = short {
            detail["short_reason"] = json!(why);
        }
    }
    if added > 0 {
        journal::Outcome::Reached(detail)
    } else {
        journal::Outcome::Unchanged(detail)
    }
}

#[cfg(test)]
mod train_verdict_tests {
    use super::*;

    /// A batch train order whose in-process posts added lines to a standing queue (3 -> 10 asked 7)
    /// closes as reached from its own read-back; one the game stopped short keeps its lines and
    /// the reason; one that added nothing is unchanged, never left open.
    #[test]
    fn an_in_process_train_closes_from_its_queue_read_back() {
        match inproc_train_outcome("Infantry", 10, 3, 10, 7, None) {
            journal::Outcome::Reached(d) => assert_eq!(
                (d["added_lines"].clone(), d.get("short").is_none()),
                (json!(7), true)
            ),
            _ => panic!("not reached"),
        }
        match inproc_train_outcome("Mountain", 4, 0, 4, 7, Some((3, "manpower".into()))) {
            journal::Outcome::Reached(d) => assert_eq!(
                (d["short"].clone(), d["short_reason"].clone()),
                (json!(3), json!("manpower"))
            ),
            _ => panic!("not reached"),
        }
        assert!(matches!(
            inproc_train_outcome("Armour", 0, 0, 0, 2, None),
            journal::Outcome::Unchanged(_)
        ));
    }
}

/// The receipt with the module's reply when the change went in process.
fn with_inproc<R: serde::Serialize>(receipt: R, reply: Option<Value>) -> Value {
    match reply {
        Some(r) => json!({"receipt":receipt,"in_process":r}),
        None => json!({"receipt":receipt}),
    }
}

/// one construction-queue order in process: the line's removal or the view's move, then the queue read
/// back until the game ran it (it runs on the next frame; a paused game runs commands too). Ok(None): the mouse path
/// runs (no channel, or the module could not explain its answer); a game refusal is the typed error.
fn construction_order_in_process(
    process: &dyn Process,
    route: &mut Option<inproc::Channel>,
    queue: &[crate::construction::InprocLine],
    line: usize,
    action: &str,
) -> Result<Option<(Value, Value)>> {
    let n = queue.len();
    let Some(target) = queue.get(line) else {
        return Err(Error::new(
            "invalid_target",
            format!("No construction line {line}: the queue has {n} (hoi4_construction_queue lists them in order)"),
        ));
    };
    let address = target.address;
    let to = inproc_construction::target_index(action, line, n);
    if action != "remove" && to.is_none() {
        return Err(Error::new(
            "invalid_arguments",
            "action must be top, up, down, bottom or remove",
        ));
    }
    if to == Some(line) {
        return Ok(Some((
            json!({"position": line, "unchanged": "already there"}),
            json!({"backend":"inprocess","posted":0}),
        )));
    }
    let reply = module_in_process(route, |ch| {
        Ok(match to {
            None => inproc_construction::remove(ch, target),
            Some(to) => inproc_construction::move_line(ch, queue, line, to),
        })
    })?;
    let Some(reply) = reply else {
        return Ok(None);
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let now = ui::read(process, crate::construction::inproc_queue)?;
        let at = now.iter().position(|l| l.address == address);
        let body = match (to, at) {
            (None, None) => {
                Some(json!({"removed": true, "lines_before": n, "lines_after": now.len()}))
            }
            (Some(want), Some(at)) if at == want => Some(json!({"from": line, "to": want})),
            _ => None,
        };
        if let Some(body) = body {
            return Ok(Some((body, reply)));
        }
        if Instant::now() >= deadline {
            return Err(Error::new(
                "input_readback_failed",
                format!("The module posted the order, but the line is at {at:?} after 3 s (wanted {to:?}; None = removed)"),
            ));
        }
        crate::phase::sleep(Duration::from_millis(30));
    }
}

/// a plan root for an own army or army group through the module, bound to `section` of the theatre front
/// `front`, split 0. it carries `divisions` (its share), never the whole group: the game puts every
/// division a root is given on that root, so a second root given all of them empties the first (ctl92a:
/// Holland's root 0 divisions, Belgium's 68). Returns the new root's id (the top order not there before) and the reply.
#[allow(clippy::too_many_arguments)]
fn new_root_in_process(
    ch: &mut inproc::Channel,
    group: u64,
    front: u64,
    section: i32,
    range: (i64, i64),
    divisions: &[u64],
    split: bool,
    known: &mut std::collections::BTreeSet<i32>,
) -> Result<(i32, Value)> {
    let req = inproc_orders::request2(
        "orders2.new_root",
        group,
        &[section as i64, range.0, range.1, i64::from(split)],
        &[],
        divisions,
        Some(front),
    )?;
    let reply = ch.orders_post(req)?;
    if inproc::game_refused(&reply) {
        return Err(inproc::refused_error("plan root"));
    }
    if !inproc::all_posted(&reply) {
        return Err(Error::new(
            "inproc_refused",
            format!(
                "the module did not post the root: {}",
                reply["reason"]
                    .as_str()
                    .or(reply["error"].as_str())
                    .unwrap_or("?")
            ),
        ));
    }
    // review 1210 S1-3: the game runs the root on a later frame: the module's own read-back (a root bound to this
    // front section that was not there before) first, else the tree polled until a top id appears that no earlier
    // read or piece of this call holds
    let module_root = reply["root_id"].as_i64().map(|r| r as i32);
    let start = std::time::Instant::now();
    let root = loop {
        let ids: Vec<i32> = if module_root.is_some_and(|r| !known.contains(&r)) {
            Vec::new()
        } else {
            inproc_orders::root_rows(&ch.orders_tree(group)?)
                .iter()
                .map(|r| r.id)
                .collect()
        };
        if let Some(r) = inproc_orders::pick_new_root(module_root, &ids, known) {
            break r;
        }
        if start.elapsed() >= inproc::IPC_SETTLE {
            return Err(Error::new(
                "inproc_unverified",
                "the root was posted; no new top order read back within the settle time (it may still come: read the plan before drawing again)",
            ));
        }
        crate::phase::sleep(std::time::Duration::from_millis(30));
    };
    known.insert(root);
    Ok((root, reply))
}

/// review 1210 S1-3: the ids of the group's top plan roots now.
fn top_ids(ch: &mut inproc::Channel, group: u64) -> Result<std::collections::BTreeSet<i32>> {
    Ok(inproc_orders::root_rows(&ch.orders_tree(group)?)
        .iter()
        .map(|r| r.id)
        .collect())
}

/// the group's divisions over `targets` (front lines as provinces) by `weights`, by place: each target
/// keeps what stands by it, the rest go to the nearest target with room (`inproc_orders::split_by_place`). `holder`
/// maps a division to the target that holds it now.
fn shares_by_place(
    process: &dyn Process,
    dir: &std::path::Path,
    group: u64,
    targets: &[Vec<i32>],
    weights: &[f64],
    holder: &BTreeMap<u64, usize>,
) -> Result<Vec<Vec<u64>>> {
    let placed = ui::read(process, |r, i| armies::group_divisions_placed(r, i, group))?;
    let pos = mapdata::positions(dir)?;
    let divs: Vec<(u64, Option<(f64, f64)>)> = placed
        .iter()
        .map(|(d, p)| (*d, p.and_then(|p| pos.get(&p).copied())))
        .collect();
    let current: Vec<Option<usize>> = divs.iter().map(|(d, _)| holder.get(d).copied()).collect();
    let lines: Vec<Vec<(f64, f64)>> = targets
        .iter()
        .map(|t| t.iter().filter_map(|p| pos.get(p).copied()).collect())
        .collect();
    let q = inproc_orders::quotas(divs.len(), weights);
    Ok(inproc_orders::split_by_place(&divs, &current, &lines, &q))
}

/// the group's order tree with each order's divisions in the group's own division addresses (the ones
/// orders2 takes and `group_divisions_placed` reads), matched by `inproc_orders::match_divisions`: an order's list did
/// not compare equal to them (o96a), so a front's own divisions read as none of its own.
fn group_tree(process: &dyn Process, ch: &mut inproc::Channel, group: u64) -> Result<Value> {
    let mut tree = ch.orders_tree(group)?;
    // the module's reference handle offset (stage2.common.handle_off: 8 on 1.20.1.0); review 1210 S3-4: a hello
    // without it is an unresolved binding, never the 1.20.1 value
    let handle_off = ch.hello["stage2"]["common"]["handle_off"]
        .as_u64()
        .ok_or_else(|| {
            Error::new(
                "binding_unresolved",
                format!(
                    "the module's hello names no stage2.common.handle_off: divisions cannot be matched on this build (hello lacks: {})",
                    inproc::hello_missing(&ch.hello).join(", ")
                ),
            )
        })?;
    let (group_divs, entry) = ui::read(process, |r, i| {
        let mut out = Vec::new();
        for d in armies::group_division_ptrs(r, i, group)? {
            out.push((d, r.u64(d + handle_off).unwrap_or(0)));
        }
        Ok((out, armies::orders::order_entry_offset(r)?))
    })?;
    let values = inproc_orders::tree_division_values(&tree);
    let matched = inproc_orders::match_divisions(&values, &group_divs, entry);
    inproc_orders::translate_divisions(&mut tree, &matched);
    tree["division_match"] = json!({"values": values.len(), "matched": matched.len()});
    Ok(tree)
}

/// divisions onto one order through the module (orders2.assign: the plan bar's assign); nothing is posted
/// for none.
fn assign_in_process(
    ch: &mut inproc::Channel,
    group: u64,
    order: i32,
    divisions: &[u64],
) -> Result<Value> {
    if divisions.is_empty() {
        return Ok(json!({"moved":0}));
    }
    let mut replies = Vec::new();
    for part in divisions.chunks(512) {
        let req = inproc_orders::request2(
            "orders2.assign",
            group,
            &[i64::from(order)],
            &[],
            part,
            None,
        )?;
        let reply = ch.orders_post(req)?;
        if inproc::game_refused(&reply) {
            return Err(inproc::refused_error("assignment"));
        }
        if !inproc::all_posted(&reply) {
            return Err(Error::new(
                "inproc_refused",
                format!(
                    "the module did not post the assignment to order {order}: {}",
                    reply["reason"]
                        .as_str()
                        .or(reply["error"].as_str())
                        .unwrap_or("?")
                ),
            ));
        }
        replies.push(reply);
    }
    Ok(json!({"moved":divisions.len(),"replies":replies}))
}

/// the group's divisions over its fronts (plan roots), by each front's weight (`weights` by root id,
/// else the front's length in provinces) and by place; every front that has a line gets at least one while there
/// are as many divisions as fronts. Each front's new divisions go to its one offensive when it has one (the attack
/// carries them), else to the front. Returns the report and the divisions each order must hold after it.
/// review 1210 S1-4: an assignment's report, the divisions each order must hold after it, and the ones moved in.
type Assigned = (
    Value,
    BTreeMap<i32, std::collections::BTreeSet<u64>>,
    std::collections::BTreeSet<u64>,
);

fn distribute_in_process(
    process: &dyn Process,
    ch: &mut inproc::Channel,
    army: &str,
    dir: &std::path::Path,
    weights: &BTreeMap<i32, f64>,
) -> Result<Assigned> {
    let group = ui::read(process, |r, i| armies::group_address(r, i, army))?;
    let tree = group_tree(process, ch, group)?;
    let roots = inproc_orders::root_rows(&tree);
    if roots.is_empty() {
        return Err(Error::new(
            "plan_front_missing",
            format!("{army} has no front to distribute its divisions over"),
        ));
    }
    let mut holder = BTreeMap::new();
    for (t, r) in roots.iter().enumerate() {
        for d in r.all_divisions() {
            holder.insert(d, t);
        }
    }
    let targets: Vec<Vec<i32>> = roots.iter().map(|r| r.provinces.clone()).collect();
    let w: Vec<f64> = roots
        .iter()
        .map(|r| {
            weights
                .get(&r.id)
                .copied()
                .unwrap_or((r.provinces.len() as f64).max(1.0))
        })
        .collect();
    let shares = shares_by_place(process, dir, group, &targets, &w, &holder)?;
    let mut rows = Vec::new();
    let mut want = BTreeMap::new();
    let mut moved = std::collections::BTreeSet::new();
    for (t, r) in roots.iter().enumerate() {
        let has = r.all_divisions();
        let to = r.assign_order();
        let on_order: std::collections::BTreeSet<u64> = if to == r.id {
            r.divisions.iter().copied().collect()
        } else {
            r.arrows
                .iter()
                .find(|(id, _)| *id == to)
                .map(|(_, d)| d.iter().copied().collect())
                .unwrap_or_default()
        };
        let moving: Vec<u64> = shares[t]
            .iter()
            .copied()
            .filter(|d| !has.contains(d))
            .collect();
        let reply = assign_in_process(ch, group, to, &moving)?;
        // review 1210 S1-4: the order must hold these divisions themselves (its share standing there and the
        // ones moved in), never a count that can be met before anything was posted
        let mut must: std::collections::BTreeSet<u64> = shares[t]
            .iter()
            .copied()
            .filter(|d| on_order.contains(d))
            .collect();
        must.extend(moving.iter().copied());
        moved.extend(moving.iter().copied());
        want.insert(to, must);
        rows.push(
            json!({"front":r.id,"order":to,"provinces":r.provinces.len(),"weight":w[t],
            "share":shares[t].len(),"held_before":has.len(),"moved_in":moving.len(),"reply":reply}),
        );
    }
    Ok((
        json!({"fronts":rows,"division_match":tree["division_match"]}),
        want,
        moved,
    ))
}

/// divisions onto one order of `army`: the listed ones, or the `count` of the group nearest the order's
/// line that it does not hold yet. Returns the report and the divisions the order must hold after it.
fn assign_order_in_process(
    process: &dyn Process,
    ch: &mut inproc::Channel,
    army: &str,
    dir: &std::path::Path,
    order: i32,
    listed: Option<&[String]>,
    count: Option<usize>,
) -> Result<Assigned> {
    let group = ui::read(process, |r, i| armies::group_address(r, i, army))?;
    let tree = group_tree(process, ch, group)?;
    let (line, on) = inproc_orders::order_row(&tree, order).ok_or_else(|| {
        Error::new(
            "invalid_arguments",
            format!("order {order} is not in {army}'s plan"),
        )
    })?;
    let divisions: Vec<u64> = match (listed, count) {
        (Some(ids), _) => ui::read(process, |r, i| armies::division_ptrs(r, i, ids))?
            .into_iter()
            .filter(|d| !on.contains(d))
            .collect(),
        (None, Some(n)) => {
            let placed = ui::read(process, |r, i| armies::group_divisions_placed(r, i, group))?;
            let pos = mapdata::positions(dir)?;
            let at: Vec<(f64, f64)> = line.iter().filter_map(|p| pos.get(p).copied()).collect();
            let mut free: Vec<(f64, u64)> = placed
                .iter()
                .filter(|(d, _)| !on.contains(d))
                .map(|(d, p)| {
                    let dist = p
                        .and_then(|p| pos.get(&p).copied())
                        .map(|(x, z)| {
                            at.iter()
                                .map(|(a, b)| (a - x).powi(2) + (b - z).powi(2))
                                .fold(f64::INFINITY, f64::min)
                        })
                        .unwrap_or(f64::INFINITY);
                    (dist, *d)
                })
                .collect();
            free.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            free.into_iter().take(n).map(|(_, d)| d).collect()
        }
        _ => {
            return Err(Error::new(
                "invalid_arguments",
                "assign needs divisions or count",
            ))
        }
    };
    let reply = assign_in_process(ch, group, order, &divisions)?;
    // review 1210 S1-4: the divisions moved in, by identity
    let want = BTreeMap::from([(order, divisions.iter().copied().collect())]);
    Ok((
        json!({"order":order,"held_before":on.len(),"moved_in":divisions.len(),"reply":reply,
               "division_match":tree["division_match"]}),
        want,
        divisions.iter().copied().collect(),
    ))
}

/// The stated front through the module: read the army's plan, resolve the province chains, then one plan root
/// (orders2.new_root, bound to the theatre front section holding the chain) per chain (or one orders.set_path on
/// `replace_order`, the first chain).
/// The journal's settle (one more battle-plan order on the army, from the external read) stays the authority.
/// execute (`run`) or stop the whole battle plan of `army` by command (family orders,
/// `orders.execute` with order id 0), for an army with no card in the bar (volunteers abroad). The
/// game's own check decides; the caller reads the plan back (armies::executing reads the plan's
/// orders when the card is not shown).
fn execute_in_process(
    process: &dyn Process,
    ch: &mut inproc::Channel,
    army: &str,
    run: bool,
) -> Result<Value> {
    if ui::read(process, |r, i| armies::orders(r, i, army))? == 0 {
        return Err(Error::new(
            "invalid_target",
            "This army has no battle plan; draw a front line first",
        ));
    }
    let group = ui::read(process, |r, i| armies::group_address(r, i, army))?;
    let req = inproc_orders::request("orders.execute", group, 0, &[], None, Some(i64::from(run)))?;
    let reply = ch.orders_post(req)?;
    if inproc::game_refused(&reply) {
        return Err(Error::new(
            "execute_refused",
            format!(
                "the game's own check refused the {}: {}",
                if run { "execute" } else { "stop" },
                reply["reason"].as_str().unwrap_or("?")
            ),
        ));
    }
    if !inproc::all_posted(&reply) {
        return Err(Error::new(
            "inproc_refused",
            format!(
                "the module did not post the {}: {}",
                if run { "execute" } else { "stop" },
                reply["reason"]
                    .as_str()
                    .or(reply["error"].as_str())
                    .unwrap_or("?")
            ),
        ));
    }
    Ok(reply)
}

fn front_in_process(
    process: &dyn Process,
    ch: &mut inproc::Channel,
    army: &str,
    st: &FrontStated,
    only: Option<&[u64]>,
) -> Result<Value> {
    let group = ui::read(process, |r, i| armies::group_address(r, i, army))?;
    // F56: the split by army is the army group's (0x1008fa850 needs the group's +0x39); one piece per root, each root
    // given its divisions (an empty split root makes no army fronts)
    let split = st.split_by_army;
    if split
        && (only.is_some()
            || !matches!(
                ui::read(process, |r, i| armies::group_armies(r, i, army)),
                Ok(Some(_))
            ))
    {
        return Err(Error::new(
            "invalid_arguments",
            "split_by_army is for an army group's front (not an army, not with divisions)",
        ));
    }
    let tree = group_tree(process, ch, group)?;
    let nodes = inproc_orders::tree_nodes(&tree)?;
    let exe = &process
        .identity()
        .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
        .exe;
    let dir = mapdata::game_dir(exe)?;
    let mut no_border: Vec<String> = Vec::new();
    let chains: Vec<Vec<i32>> = match (&st.provinces, &st.against) {
        (Some(p), _) => {
            if let Some(bad) = front_plan::foreign_province(process, &dir, p)? {
                return Err(Error::new(
                    "invalid_arguments",
                    format!("province {bad} is not in a state the player controls"),
                ));
            }
            vec![p.clone()]
        }
        (None, Some((tags, own))) => {
            // every border asked: a tag without a border in the given states is named, the others go on
            let mut all = Vec::new();
            let mut none = Vec::new();
            for tag in tags {
                match front_plan::border_front_provinces(
                    process,
                    &dir,
                    tag,
                    own.as_deref(),
                    st.host.as_deref(),
                    st.facing,
                ) {
                    Ok(c) => all.extend(c),
                    Err(e) if e.code == "no_border" && tags.len() > 1 => none.push(tag.clone()),
                    Err(e) => return Err(e),
                }
            }
            if all.is_empty() {
                return Err(Error::new(
                    "no_border",
                    format!("No own border against any of {tags:?} in the given states"),
                ));
            }
            no_border = none;
            all
        }
        _ => return Err(Error::new("invalid_arguments", "no front stated")),
    };
    let ids = inproc_orders::all_ids(&nodes);
    let mut replies = Vec::new();
    let coverage;
    if let Some(order) = st.replace {
        if !ids.contains(&order) {
            return Err(Error::new(
                "invalid_arguments",
                format!("order {order} is not in {army}'s plan"),
            ));
        }
    }
    // A FRONT ROOT TAKES NO NEW PATH: the game binds a plan root to one front section and
    // refuses orders.set_path on it (s89b O4: 'replace_order on the LOCKED root ->
    // refused_by_game_check'; w187a5 and w189a: every capitulation redraw of Army
    // Group 1's front 130 and Army Group 2's front 157 refused, 'front line', nothing posted).
    // A root named by replace_order is widened by roots of their own on the pieces of the
    // stated border that no standing root holds; set_path stays for the other orders.
    let replace_root = st
        .replace
        .filter(|o| inproc_orders::root_rows(&tree).iter().any(|r| r.id == *o));
    if let Some(order) = st.replace.filter(|_| replace_root.is_none()) {
        // one path per order: the longest stretch of the stated border (an against border may
        // come in several stretches; the first one read was not always the main one)
        let path = chains.iter().max_by_key(|c| c.len()).unwrap_or(&chains[0]);
        // review 1210 S2-1: an arrow's own path is re-derived by the game: the line goes to its target line (as the
        // offensive does); the settle compares that order's line before and after (its id never grows)
        let to = inproc_orders::path_target(&nodes, order);
        let line_before = inproc_orders::order_line(&nodes, to).unwrap_or_default();
        let req = inproc_orders::request("orders.set_path", group, to, path, None, None)?;
        replies.push(ch.orders_post(req)?);
        coverage = json!({"set_path":{"order":to,"asked_order":order,"before":line_before}});
    } else {
        // s89a/s89b: COrderNewFrontCommand is the OFFENSIVE (an arrow and its target line in
        // enemy land under the parent front; the game drops every own province), so a front line by command is a plan
        // root bound to the theatre front section holding the chain, one per chain (an army or army group may hold
        // several fronts). A root needs no parent: parent_order is ignored here. s89b: the root equals the Z click's
        // order field by field (kind, flags, provinces, divisions) in 0.48 s against 2.72 s
        let _ = (st.parent, &ids);
        if !inproc::family_usable(&ch.hello, "orders2", inproc::mode()) {
            return Err(Error::new(
                "inproc_refused",
                "a front line by command is a plan root (family orders2), which is not usable here",
            ));
        }
        // a root binds to ONE section (one enemy's border): the line's pieces by section, one root
        // each, created together; the group's divisions split over the fronts it has and the new ones by length and
        // place; the provinces no section holds are reported (the game would have cut them silently)
        let fronts = ch.fronts(group)?;
        let mut pieces: Vec<(u64, i32, Vec<i32>)> = Vec::new();
        let mut uncovered: Vec<i32> = Vec::new();
        for chain in &chains {
            let (found, left) = inproc_orders::section_pieces(&fronts, chain);
            for (addr, sec, provs) in found {
                match pieces
                    .iter_mut()
                    .find(|(a, s2, _)| *a == addr && *s2 == sec)
                {
                    Some(p) => p.2.extend(provs),
                    None => pieces.push((addr, sec, provs)),
                }
            }
            uncovered.extend(left);
        }
        if pieces.is_empty() {
            return Err(Error::new(
                "plan_front_missing",
                "no front of the group's theatre touches the stated line (a root binds to an existing front)",
            ));
        }
        let roots = inproc_orders::root_rows(&tree);
        let mut held_pieces = 0;
        if let Some(order) = replace_root {
            let before = pieces.len();
            pieces = inproc_orders::pieces_off_roots(pieces, &roots);
            held_pieces = before - pieces.len();
            if pieces.is_empty() {
                return Err(Error::new(
                    "invalid_arguments",
                    format!(
                        "every piece of the stated border lies on a standing front of {army} (order {order} is a plan root: the game gives a root no new path)"
                    ),
                ));
            }
        }
        let mut holder = BTreeMap::new();
        for (t, r) in roots.iter().enumerate() {
            for d in r.all_divisions() {
                holder.insert(d, t);
            }
        }
        // a front for named divisions is one root (the longest piece) given exactly those
        // divisions, as the UI's front drawn with a partial selection: the game puts every division a root is given
        // on that root, off its old order; the other divisions and the standing orders are left alone
        if let Some(only) = only {
            let (k, (addr, sec, provs)) = pieces
                .iter()
                .enumerate()
                .max_by_key(|(_, p)| p.2.len())
                .ok_or_else(|| Error::new("plan_front_missing", "no piece of the stated line"))?;
            let range = inproc_orders::section_range(
                &inproc_orders::section_provinces(&fronts, *addr, *sec),
                provs,
            );
            let mut known = top_ids(ch, group)?;
            let (root, reply) =
                new_root_in_process(ch, group, *addr, *sec, range, only, false, &mut known)?;
            replies.push(reply);
            let left: Vec<usize> = (0..pieces.len()).filter(|i| *i != k).collect();
            coverage = json!({"asked": chains.iter().map(Vec::len).sum::<usize>(), "uncovered": uncovered,
                "roots": [{"root": root, "section": sec, "provinces": provs.len(), "divisions": only.len(),
                    "range": [range.0, range.1]}],
                "pieces_left": left.len(), "no_border": no_border, "divisions_only": true});
            for r in &replies {
                if inproc::game_refused(r) {
                    return Err(inproc::refused_error("front line"));
                }
                if !inproc::all_posted(r) {
                    return Err(Error::new(
                        "inproc_refused",
                        format!(
                            "the module did not post the front: {}",
                            r["reason"].as_str().or(r["error"].as_str()).unwrap_or("?")
                        ),
                    ));
                }
            }
            return Ok(
                json!({"chains":chains.iter().map(Vec::len).collect::<Vec<_>>(),"coverage":coverage,
                "replies":replies}),
            );
        }
        // A REPEAT FRONT REBALANCES, IT DRAWS NO SECOND ROOT (a chain36 game: an army's border drawn twice
        // stood on 14 roots, 7 of them copies, and 16 of its 20 divisions on none): a piece the
        // standing roots already hold gets no root of its own; the army's divisions split over the
        // roots it has, and the ones on none (joined since) are assigned to them
        if replace_root.is_none() {
            let before = pieces.len();
            pieces = inproc_orders::repeat_pieces(pieces, &roots);
            held_pieces = before - pieces.len();
        }
        let mut targets: Vec<Vec<i32>> = roots.iter().map(|r| r.provinces.clone()).collect();
        targets.extend(pieces.iter().map(|p| p.2.clone()));
        let weights: Vec<f64> = targets.iter().map(|t| (t.len() as f64).max(1.0)).collect();
        let shares = shares_by_place(process, &dir, group, &targets, &weights, &holder)?;
        let mut made = Vec::new();
        // review 1210 S1-3: the ids before, read once for every piece (a root of piece k-1 that appears only after
        // piece k was posted is never taken for piece k's)
        let mut known = top_ids(ch, group)?;
        for (k, (addr, sec, provs)) in pieces.iter().enumerate() {
            let share = &shares[roots.len() + k];
            // F62 (w27b: root 67 for the border with 61 ran over 62, 64, 59, 58): the root spans the stated piece of
            // its section, not the whole section (0..100000)
            let range = inproc_orders::section_range(
                &inproc_orders::section_provinces(&fronts, *addr, *sec),
                provs,
            );
            let (root, reply) =
                new_root_in_process(ch, group, *addr, *sec, range, share, split, &mut known)
                    .map_err(|e| {
                        if made.is_empty() {
                            e
                        } else {
                            // pieces already posted are named, never hidden behind a bare error
                            Error::new(
                                e.code,
                                format!(
                                    "{} (roots already made by this call: {made:?})",
                                    e.message
                                ),
                            )
                        }
                    })?;
            made.push(
                json!({"root":root,"section":sec,"provinces":provs.len(),"divisions":share.len()}),
            );
            replies.push(reply);
        }
        // a division the split gives a standing front that it does not hold yet (one no front held) goes to it
        let mut assigned = Vec::new();
        for (order, moving) in inproc_orders::root_assignments(&roots, &shares) {
            assigned.push(assign_in_process(ch, group, order, &moving)?);
        }
        let asked: usize = chains.iter().map(Vec::len).sum();
        coverage = json!({"asked":asked,"on_roots":asked - uncovered.len(),"uncovered":uncovered,
            "roots":made,"standing_fronts":roots.len(),"assigned":assigned,"no_border":no_border,
            "held_before":roots.iter().flat_map(|r| r.all_divisions()).collect::<std::collections::BTreeSet<u64>>().len(),
            "widened_root":replace_root,"pieces_on_standing_roots":held_pieces});
    }
    for r in &replies {
        if inproc::game_refused(r) {
            return Err(inproc::refused_error("front line"));
        }
        if !inproc::all_posted(r) {
            return Err(Error::new(
                "inproc_refused",
                format!(
                    "the module did not post the front: {}",
                    r["reason"].as_str().or(r["error"].as_str()).unwrap_or("?")
                ),
            ));
        }
    }
    Ok(
        json!({"chains":chains.iter().map(Vec::len).collect::<Vec<_>>(),"coverage":coverage,"replies":replies}),
    )
}

#[cfg(test)]
mod bridge_slice3_tests {
    use super::*;

    /// A REPEAT FRONT IS JUDGED BY THE DIVISIONS IT PUT ON THE STANDING ROOTS (a 1936 bed: 17 of
    /// 20 repeat fronts closed NotApplied on "no new order id" while their divisions were assigned).
    #[test]
    fn a_repeat_front_is_judged_by_the_divisions_its_roots_hold() {
        let cov = json!({"roots": [], "assigned": [{"moved": 2}, {"moved": 1}], "held_before": 3});
        let plan = |ids: &[&[&str]]| {
            Value::Array(
                ids.iter()
                    .enumerate()
                    .map(|(i, d)| json!({"id": i as i64 + 1, "division_ids": d}))
                    .collect(),
            )
        };
        let now = [1, 2];
        let full = plan(&[&["a", "b", "c"], &["d", "e", "f"]]);
        assert_eq!(
            repeat_verdict(&cov, &now, &full).map(|v| v.0),
            Some(settle::Verdict::Reached)
        );
        let part = plan(&[&["a", "b", "c"], &["d"]]);
        assert_eq!(
            repeat_verdict(&cov, &now, &part).map(|v| v.0),
            Some(settle::Verdict::Diverged)
        );
        let none = plan(&[&["a", "b"], &["c"]]);
        assert_eq!(
            repeat_verdict(&cov, &now, &none).map(|v| v.0),
            Some(settle::Verdict::Unchanged)
        );
        // a call that drew a root, or moved nothing, is judged by its new order ids as before
        assert!(repeat_verdict(
            &json!({"roots": [{"root": 9}], "assigned": [{"moved": 2}], "held_before": 3}),
            &now,
            &full
        )
        .is_none());
        assert!(repeat_verdict(
            &json!({"roots": [], "assigned": [], "held_before": 3}),
            &now,
            &full
        )
        .is_none());
    }

    #[test]
    fn a_group_front_split_by_army_is_stated_only_when_asked() {
        // F56 (round 28): split_by_army carries the UI's split 1 for an army group; default split 0
        let args = |v: Value| v.as_object().cloned().unwrap();
        let st = front_stated(&args(json!({"against":"POL","split_by_army":true})))
            .unwrap()
            .unwrap();
        assert!(st.split_by_army);
        let st = front_stated(&args(json!({"against":"POL"})))
            .unwrap()
            .unwrap();
        assert!(!st.split_by_army);
    }

    #[test]
    fn a_front_against_own_states_needs_no_state_and_a_wider_section_is_placed_with_its_span() {
        // live probe 13+ (probe-b): against + own_states alone was refused "state_id must be 1..4095"
        assert_eq!(front_state_arg(None, true).unwrap(), None);
        assert!(front_state_arg(None, false).is_err());
        assert_eq!(front_state_arg(Some(&json!(69)), true).unwrap(), Some(69));
        // the game bound root 348 to a 27-state section: placed, with the span
        let plan = json!([{"id":348,"line":{"states":[54,53,9]}},{"id":12,"line":{"states":[1]}}]);
        let w = wider_front(&[12], &[12, 348], &plan).unwrap();
        assert_eq!(w["span_states"], json!([9, 53, 54]));
        assert!(wider_front(&[12], &[12], &plan).is_none());
        // narrow: the own states are the drag's stretch
        let a = json!({"own_states":[54,53,972]});
        assert_eq!(
            narrow_segment(a.as_object().unwrap()).unwrap(),
            vec![54, 53, 972]
        );
        let b = json!({"own_states":[54],"from_state":3});
        assert!(narrow_segment(b.as_object().unwrap()).is_err());
    }

    #[test]
    fn supply_rows_carry_each_divisions_order_or_null() {
        let mut rows = vec![json!({"id":"a"}), json!({"id":"b"})];
        let m: std::collections::BTreeMap<String, Value> = [(
            "a".to_string(),
            json!({"moving_to":281,"plan_order":70,"in_combat":false}),
        )]
        .into_iter()
        .collect();
        attach_division_orders(&mut rows, Some(&m));
        assert_eq!(rows[0]["moving_to"], 281);
        assert_eq!(rows[0]["plan_order"], 70);
        assert_eq!(rows[1]["plan_order"], Value::Null);
        attach_division_orders(&mut rows, None);
        assert_eq!(rows[0]["in_combat"], Value::Null);
    }

    #[test]
    fn an_execute_is_not_held_back_by_orders_without_divisions_and_restarts_a_running_card() {
        // live F30 (w16b): Army 8 executing, orders 385 (4 divisions) and 382 (0) unexecuted -> NotApplied
        use armies::{execute_step, ExecuteStep};
        assert_eq!(
            execute_step(true, true, &[(385, 4), (382, 0)]),
            ExecuteStep::Restart
        );
        assert_eq!(
            execute_step(true, true, &[(382, 0)]),
            ExecuteStep::NoDivisions(vec![(382, 0)])
        );
        assert_eq!(execute_step(false, true, &[(385, 4)]), ExecuteStep::Press);
        assert_eq!(execute_step(true, true, &[]), ExecuteStep::Done);
        assert_eq!(
            split_unexecuted(vec![(385, 4), (382, 0)]),
            (vec![(385, 4)], vec![382])
        );
    }

    #[test]
    fn a_held_move_names_what_it_took_off_which_order_and_reads_it_back() {
        // round 22 (w23l3): Armee West Nord's area defence walked the moved divisions back; hold takes them off first
        let ids: Vec<String> = ["33:1", "33:2", "33:3"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let before: std::collections::BTreeMap<String, Value> = [
            ("33:1".to_string(), json!({"plan_order": 81})),
            ("33:2".to_string(), json!({"plan_order": 81})),
            ("33:3".to_string(), json!({"plan_order": 0})),
        ]
        .into();
        let held = held_by_order(&ids, &before);
        assert_eq!(held.len(), 1);
        assert_eq!(held[&81], vec!["33:1".to_string(), "33:2".to_string()]);
        let after: std::collections::BTreeMap<String, Value> = [
            ("33:1".to_string(), json!({"plan_order": 0})),
            ("33:2".to_string(), json!({"plan_order": 0})),
        ]
        .into();
        let r = unassign_report(&held, &after);
        assert_eq!(r["count"], json!(2));
        assert_eq!(r["still_held"], json!([]));
        assert_eq!(r["orders"][0]["order"], json!(81));
        assert_eq!(r["orders"][0]["plan_order_after"]["33:1"], json!(0));
        // an order that still holds one is named
        let stuck: std::collections::BTreeMap<String, Value> = [
            ("33:1".to_string(), json!({"plan_order": 0})),
            ("33:2".to_string(), json!({"plan_order": 81})),
        ]
        .into();
        assert_eq!(
            unassign_report(&held, &stuck)["still_held"],
            json!(["33:2"])
        );
        // nothing held: nothing to take off
        assert!(held_by_order(&ids[2..], &before).is_empty());
    }

    #[test]
    fn a_named_move_that_did_not_take_says_which_divisions_and_why() {
        // live F38 (w19b): the strike's re-send failed with an empty reason
        let ids: Vec<String> = ["a", "b", "c", "d", "e"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let headings: std::collections::BTreeMap<String, i32> =
            [("a".to_string(), 6332), ("b".to_string(), 7000)]
                .into_iter()
                .collect();
        let at: std::collections::BTreeMap<String, Option<i32>> = [
            ("a".to_string(), Some(6402)),
            ("b".to_string(), Some(6402)),
            ("c".to_string(), Some(6402)),
            ("d".to_string(), None),
            ("e".to_string(), Some(6332)),
        ]
        .into_iter()
        .collect();
        let orders: std::collections::BTreeMap<String, Value> =
            [("c".to_string(), json!({"in_combat": true}))]
                .into_iter()
                .collect();
        let v = not_moved(&ids, 6332, &headings, &at, Some(&orders));
        let why: Vec<(&str, &str)> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r["id"].as_str().unwrap(), r["why"].as_str().unwrap()))
            .collect();
        assert_eq!(
            why,
            vec![
                ("b", "heading_elsewhere"),
                ("c", "in_combat"),
                ("d", "unplaced")
            ]
        );
    }

    #[test]
    fn reach_takes_one_state_id_or_a_list_never_both() {
        let m = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(
            reach_state_args(&m(json!({"state_id":763}))).unwrap(),
            vec![763]
        );
        assert_eq!(
            reach_state_args(&m(json!({"state_ids":[5,763]}))).unwrap(),
            vec![5, 763]
        );
        assert!(reach_state_args(&m(json!({"state_id":763,"state_ids":[5]}))).is_err());
        assert!(reach_state_args(&m(json!({"state_ids":[]}))).is_err());
        assert!(reach_state_args(&m(json!({"state_id":0}))).is_err());
        assert!(reach_state_args(&m(json!({}))).is_err());
    }

    #[test]
    fn with_two_front_parts_the_offensive_hangs_under_the_one_nearest_its_objective() {
        // live F25 (w15e): Armee Nord fronts 67 (state 5) and 68 (state 188); 763's objective 6332
        let plan = json!([{"id":67,"kind":"front","line":{"ids":[10,11]}},
                          {"id":68,"kind":"front","line":{"ids":[20,21]}}]);
        let at = |p: i32| match p {
            10 | 11 => Some((0.0, f64::from(p))),
            20 | 21 => Some((100.0, f64::from(p))),
            6332 => Some((5.0, 10.0)),
            _ => None,
        };
        assert_eq!(nearest_front(&plan, &[6332], at, None), Some(67));
        let one = json!([{"id":67,"kind":"front","line":{"ids":[10]}}]);
        assert_eq!(nearest_front(&one, &[6332], at, None), None);
        // live F36 (w18): 67 stands on state 5, nearer on the map but with no land route over own ground; 68 has
        // one: the front that touches the objective by land wins
        let land: std::collections::HashMap<i32, u32> = [(20, 3), (21, 2)].into_iter().collect();
        assert_eq!(nearest_front(&plan, &[6332], at, Some(&land)), Some(68));
    }

    #[test]
    fn a_narrow_front_says_what_it_covers_or_why_it_was_not_drawn() {
        // live F24 (w14b): Panzergruppe Nord own_states [9,74] -> line over 9 states, Verified with no word
        let plan = json!([{"id":356,"line":{"states":[74,9,69,66,65,64,75,972,4]}}]);
        let w = stretch_wider(&[352], &[352, 356], &plan, &[9, 74]).unwrap();
        assert_eq!(w["outside"], json!([4, 64, 65, 66, 69, 75, 972]));
        let tight = json!([{"id":356,"line":{"states":[9,74]}}]);
        assert!(stretch_wider(&[352], &[352, 356], &tight, &[9, 74]).is_none());
        // Army 8: the drag found too few highlighted points
        let e = Error::new("input_geometry_unverified", "not highlighted");
        let n = narrow_refusal(true, 61, Some(&[59, 60]), e);
        assert_eq!(n.code, "narrow_unavailable");
        assert_eq!(n.data.unwrap()["own_states"], json!([59, 60]));
        let e = Error::new("input_geometry_unverified", "x");
        assert_eq!(
            narrow_refusal(false, 61, None, e).code,
            "input_geometry_unverified"
        );
    }

    #[test]
    fn an_offensive_without_a_province_aims_at_the_states_victory_point_else_its_far_side() {
        // live probe 13+ (probe-a2): 763 alone drew the arrow to 85; 763's victory point 6332 was retaken
        let vps = [(6332, 10.0), (281, 1.0)];
        let provs = [281, 348, 395, 3384, 6332, 11265];
        assert_eq!(
            default_objective(false, Some(&vps), &provs, &[], |_| None),
            Some(6332)
        );
        // no victory point: the province farthest from the front
        let at = |p: i32| Some((f64::from(p), 0.0));
        assert_eq!(
            default_objective(false, None, &[1, 5, 9], &[(0.0, 0.0)], at),
            Some(9)
        );
        assert_eq!(default_objective(false, None, &[1, 5, 9], &[], at), None);
        // live F23 (w14a): the stroke at 6332's depth went to 85; by the stroke, the province nearest the front
        assert_eq!(
            default_objective(true, Some(&vps), &[1, 5, 9], &[(0.0, 0.0)], at),
            Some(1)
        );
        assert_eq!(
            default_objective(true, Some(&vps), &provs, &[], at),
            Some(6332)
        );
        let plan = json!([{"line":{"ids":[6402,11245]}}]);
        assert_eq!(plan_line_ids(&plan), vec![6402, 11245]);
    }

    #[test]
    fn the_supply_summary_keeps_the_nodes_and_the_worst_overdrawn_provinces() {
        let mut o = json!({"divisions": [1], "provinces": [1], "states": [1],
            "supply_nodes": [{"node": 3, "kind": "hub", "province_id": 9}],
            "below_50": (0..20).collect::<Vec<i32>>(),
            "overdrawn_provinces": (0..50).map(|i| json!({"province_id": i, "shortfall": f64::from(i)})).collect::<Vec<_>>()});
        supply_summary_trim(o.as_object_mut().unwrap());
        assert!(
            o.get("divisions").is_none()
                && o.get("provinces").is_none()
                && o.get("states").is_none()
        );
        assert_eq!(o["supply_nodes"][0]["node"], 3);
        assert_eq!(o["below_50"].as_array().unwrap().len(), 10);
        let od = o["overdrawn_provinces"].as_array().unwrap();
        assert_eq!(
            (od.len(), od[0]["province_id"].clone()),
            (40, json!(49)),
            "the worst first"
        );
    }

    #[test]
    fn an_objective_we_already_control_is_never_chosen() {
        // recorded: a capital's victory point reached by the group's offensive stood on two roots' own front lines,
        // and the same objective re-sent made nothing every time
        let vps = [(3544, 10.0), (100, 1.0)];
        let provs = [3544, 100, 200];
        let held: std::collections::BTreeSet<i32> = [3544].into_iter().collect();
        let (v, p) = objective_candidates(Some(&vps), &provs, Some(&held));
        assert_eq!(
            default_objective(false, v.as_deref(), &p, &[], |_| None),
            Some(100)
        );
        let all: std::collections::BTreeSet<i32> = provs.into_iter().collect();
        let (v, p) = objective_candidates(Some(&vps), &provs, Some(&all));
        assert!(
            p.is_empty() && v.unwrap().is_empty(),
            "a state fully held leaves nothing to aim at"
        );
        let (v, p) = objective_candidates(Some(&vps), &provs, None);
        assert_eq!(
            (v.unwrap().len(), p.len()),
            (2, 3),
            "unread controllers keep every candidate"
        );
    }

    #[test]
    fn a_bare_time_call_is_a_read() {
        // live probe 13+: `hoi4_time {}` answered "Supply a clock target"
        assert!(time_is_read(&json!({})));
        assert!(time_is_read(&json!({"request_id":"r"})));
        assert!(!time_is_read(&json!({"speed":2})));
        assert!(!time_is_read(&json!({"paused":true})));
    }

    #[test]
    fn one_order_is_deleted_only_in_process() {
        // live F17 (w8/f17_delete.json): under auto the clicks left the offensive in place
        assert_eq!(
            delete_route_required(false).unwrap_err().code,
            "capability_unavailable"
        );
        assert!(delete_route_required(true).is_ok());
    }

    #[test]
    fn a_delete_of_an_order_not_in_the_plan_is_refused_before_any_post() {
        // live F16 S6: delete_order 99999 answered Verified {orders_left 0}
        let e = delete_target(&[], "Armee Nord", 99999).unwrap_err();
        assert_eq!(e.code, "invalid_arguments");
        assert!(delete_target(&[68, 71], "Armee Nord", 72).is_err());
        assert!(delete_target(&[68, 71], "Armee Nord", 71).is_ok());
    }

    #[test]
    fn a_front_by_state_faces_that_state_against_its_controller() {
        let st = front_for_state(42, "ITA", "ETH", None).unwrap();
        let (tags, own) = st.against.clone().unwrap();
        assert_eq!(tags, vec!["ITA".to_string()]);
        assert_eq!(own, None);
        assert_eq!(st.facing, Some(42));
        assert!(st.provinces.is_none() && st.host.is_none());
        assert!(st.parent.is_none() && st.replace.is_none());
        // live F16 S2: a from_state stretch is never a plan root (it binds to the whole section): the drag draws it
        assert!(front_for_state(42, "ITA", "ETH", Some(&[271, 272])).is_none());
        assert!(front_for_state(42, "ITA", "ETH", Some(&[271])).is_none());
        // the player's own state, or one nobody controls on the map: the drag path decides (it refuses own states)
        assert!(front_for_state(42, "ETH", "ETH", None).is_none());
        assert!(front_for_state(42, "", "ETH", None).is_none());
    }

    #[test]
    fn a_delete_reply_is_posted_refused_or_the_guis() {
        let posted = json!({"ok":true,"posted":1,"objects":1,"per_object":[{"obj":"0x1","result":"posted"}],"stage":"executed"});
        assert!(delete_outcome(posted).unwrap().is_some());
        let refused = json!({"ok":false,"posted":0,"objects":1,"per_object":[{"obj":"0x1","result":"refused_by_game_check"}]});
        assert_eq!(
            delete_outcome(refused).unwrap_err().code,
            "refused_by_game_check"
        );
        let module = json!({"ok":false,"posted":0,"objects":1,"per_object":[{"obj":"0x1","result":"not_own"}]});
        assert!(delete_outcome(module).unwrap().is_none());
    }
}

/// How a hoi4_army_move settles (R-q19): confirmed only when some
/// division heads for the target (`heading`; divisions already standing there are sent nothing
/// by the pre-check), or every division waits in an own port for a sea transfer (which shows no
/// heading until it sails). Divisions that moved elsewhere are not this order's success (they are
/// reported in the detail: `under_way_by_other_route`, headings, provinces): J2n's 'Army 7 to the
/// port state 58' read divisions_heading 0 and under_way_by_other_route true, was answered
/// Verified, and the army never reached state 58 in 30 days. Pure.
#[derive(Debug, PartialEq, Eq)]
enum MoveSettled {
    Reached,
    Diverged,
    Unchanged,
}

fn move_settled(heading: usize, in_ports: bool, retry: bool) -> MoveSettled {
    if heading > 0 || in_ports {
        MoveSettled::Reached
    } else if retry {
        MoveSettled::Diverged
    } else {
        MoveSettled::Unchanged
    }
}

#[cfg(test)]
mod move_settle_tests {
    use super::*;

    #[test]
    fn a_correct_multi_leg_move_is_confirmed_by_its_path_end() {
        // a long route whose first leg heads for a port: no division's order target is in the
        // target state, but two movement paths end there (divisions_heading_by_path 2, counted
        // into the heading): confirmed, not ordered again
        let (by_target, by_path) = (0usize, Some(2usize));
        let heading = by_path.map_or(by_target, |p| by_target.max(p));
        assert_eq!(move_settled(heading, false, false), MoveSettled::Reached);
    }

    #[test]
    fn r_q19_a_move_whose_divisions_head_elsewhere_is_not_confirmed() {
        // J2n 04.01.01: Army 7 (2 divisions) -> state 58: divisions_heading 0, they moved
        // elsewhere: not confirmed (a first try Unchanged, a retry Diverged)
        assert_eq!(move_settled(0, false, false), MoveSettled::Unchanged);
        assert_eq!(move_settled(0, false, true), MoveSettled::Diverged);
        assert_eq!(move_settled(2, false, false), MoveSettled::Reached);
        assert_eq!(move_settled(0, true, false), MoveSettled::Reached);
    }
}

#[cfg(test)]
mod module_clock_tests {
    use super::module_clock_served;
    use serde_json::json;

    #[test]
    fn the_module_serves_the_clock_only_with_posting_on_and_the_pause_scanned() {
        let speed = json!({"op": "post", "cmd": "set_game_speed", "speed": 4});
        let pause = json!({"op": "post", "cmd": "set_game_speed", "pause": 0});
        let on = json!({"post": {"enabled": true, "allow": ["set_game_speed", "production"]}, "clock": {"pause": true}});
        assert!(module_clock_served(&on, &speed) && module_clock_served(&on, &pause));
        let no_toggle = json!({"post": {"enabled": true, "allow": ["set_game_speed"]}, "clock": {"pause": false}});
        assert!(
            module_clock_served(&no_toggle, &speed) && !module_clock_served(&no_toggle, &pause)
        );
        let older = json!({"post": {"enabled": true, "allow": ["set_game_speed"]}});
        assert!(!module_clock_served(&older, &pause));
        let off = json!({"post": {"enabled": false, "allow": ["set_game_speed"]}, "clock": {"pause": true}});
        assert!(!module_clock_served(&off, &speed));
        let not_opted =
            json!({"post": {"enabled": true, "allow": ["production"]}, "clock": {"pause": true}});
        assert!(!module_clock_served(&not_opted, &speed));
    }
}

/// The clock write through the module (the core's speed writer's own arguments, through `clock_request` and the
/// clock journal), against a fake module: a Unix socket speaking the module's protocol, holding a game clock.
#[cfg(all(test, unix))]
mod module_clock_write_tests {
    use super::{clock_answer, clock_request, inproc, inproc_session, ClockIo, ClockWriter};
    use crate::actions::{Action, Epoch, Journal, State};
    use crate::error::{Error, Result};
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// The fake game clock (paused, speed) and the posts the fake module took.
    #[derive(Default)]
    struct Game {
        clock: Mutex<(bool, u8)>,
        posts: Mutex<Vec<Value>>,
    }

    /// A fake module; `serve_clock` false answers every clock post "posting off" before the game.
    fn fake(tag: &str, serve_clock: bool) -> (String, Arc<Game>) {
        let dir = std::env::temp_dir().join(format!("mcw{}{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("s").display().to_string();
        std::fs::write(format!("{path}.token"), "t0k").unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let game = Arc::new(Game::default());
        *game.clock.lock().unwrap() = (true, 0);
        let g = game.clone();
        std::thread::spawn(move || {
            for c in listener.incoming() {
                let Ok(c) = c else { return };
                let g = g.clone();
                std::thread::spawn(move || {
                    let mut w = c.try_clone().unwrap();
                    for line in BufReader::new(c).lines() {
                        let Ok(line) = line else { return };
                        let req: Value = serde_json::from_str(&line).unwrap();
                        let id = req["id"].clone();
                        let reply = match req["op"].as_str().unwrap() {
                            "hello" => json!({"v":1,"id":id,"op":"hello","ok":true,
                                "post":{"enabled":true,"allow":["set_game_speed"]},"clock":{"pause":true}}),
                            "post" if !serve_clock => json!({"v":1,"id":id,"op":"post","ok":false,
                                "error":"posting off","stage":"none"}),
                            "post" => {
                                g.posts.lock().unwrap().push(req.clone());
                                let mut c = g.clock.lock().unwrap();
                                if let Some(p) = req["pause"].as_i64() {
                                    c.0 = p != 0;
                                }
                                if let Some(s) = req["speed"].as_i64() {
                                    c.1 = s as u8;
                                }
                                json!({"v":1,"id":id,"op":"post","ok":true,"result":"executed",
                                    "stage":"executed","paused_after":c.0,"speed_after":c.1})
                            }
                            other => {
                                json!({"v":1,"id":id,"op":other,"ok":false,"error":"unknown op"})
                            }
                        };
                        if w.write_all(format!("{reply}\n").as_bytes()).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (path, game)
    }

    fn epoch() -> Epoch {
        Epoch {
            game: crate::platform::Identity {
                pid: 1,
                start_ticks: "1".into(),
                exe: "/game/hoi4".into(),
                uid: 501,
            },
            campaign: "c".into(),
            player: "GER".into(),
        }
    }

    /// The game read through the fake clock; keys counted and never reaching anything.
    struct FakeIo {
        game: Arc<Game>,
        preflights: usize,
        keys: usize,
    }
    impl ClockIo for FakeIo {
        fn observe(&mut self) -> Result<State> {
            let (paused, speed) = *self.game.clock.lock().unwrap();
            Ok(State {
                epoch: epoch(),
                paused,
                speed,
            })
        }
        fn live(&self, _epoch: &Epoch) -> Result<()> {
            Ok(())
        }
        fn keys_preflight(&mut self) -> Result<()> {
            self.preflights += 1;
            Ok(())
        }
        fn key_step(&mut self, _action: &Action) -> Result<bool> {
            self.keys += 1;
            Err(Error::new(
                "input_readback_failed",
                "no key reaches the fake game",
            ))
        }
    }

    fn write(
        args: Value,
        path: &str,
        game: &Arc<Game>,
        journal: &mut Journal,
    ) -> (Value, usize, usize, Duration) {
        let session: &'static inproc_session::Session =
            Box::leak(Box::new(inproc_session::Session::new()));
        let (_, _token, steps) = clock_request(args.as_object().unwrap()).unwrap();
        let ch = inproc::Channel::connect_at(session, path).expect("channel");
        let mut w = ClockWriter::new(
            FakeIo {
                game: game.clone(),
                preflights: 0,
                keys: 0,
            },
            Some(ch),
        );
        let t = Instant::now();
        let mut receipts = Vec::new();
        let mut route = "none";
        for (id, action) in steps {
            match journal.execute(&id, &epoch(), action, &mut w, Duration::from_secs(1)) {
                Ok(r) => receipts.push(serde_json::to_value(r).unwrap()),
                Err(e) => receipts.push(json!({"error": e.code})),
            }
            if w.route != "none" {
                route = w.route;
            }
        }
        let ms = t.elapsed();
        (
            clock_answer(receipts, route),
            w.io.preflights,
            w.io.keys,
            ms,
        )
    }

    #[test]
    fn the_core_speed_write_goes_by_the_module_with_no_key_and_reads_the_clock_back() {
        let (path, game) = fake("on", true);
        let dir = std::env::temp_dir().join(format!("mcwj{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut journal = Journal::open(&dir.join("clock-actions.jsonl")).unwrap();
        // the core's exact arguments (exec_loop::speed_args), speed and pause together
        let args = crate::exec_loop::speed_args(
            &json!({"speed": 4, "paused": false}),
            "run",
            60791052,
            "lease",
        );
        let (answer, preflights, keys, took) = write(args, &path, &game, &mut journal);
        eprintln!(
            "module clock write (speed and pause, two posts): {} ms",
            took.as_millis()
        );
        assert_eq!(answer["route"], "module");
        assert_eq!(answer["receipt"]["status"], "Verified");
        assert_eq!(answer["speed_receipt"]["status"], "Verified");
        assert_eq!(answer["clock"], json!({"paused": false, "speed": 4}));
        assert!(crate::exec_loop::clock_read_back(&answer, Some(4)));
        assert_eq!(
            (preflights, keys),
            (0, 0),
            "no key preflight and no key when the module serves"
        );
        assert_eq!(game.posts.lock().unwrap().len(), 2);
        assert!(
            took < Duration::from_millis(900),
            "a module write takes tens of ms (two posts spaced), {took:?}"
        );
        // the same request id again: the journal's receipt, nothing posted again
        let again = crate::exec_loop::speed_args(
            &json!({"speed": 4, "paused": false}),
            "run",
            60791052,
            "lease",
        );
        let (answer, _, _, _) = write(again, &path, &game, &mut journal);
        assert_eq!(answer["receipt"]["status"], "Verified");
        assert_eq!(game.posts.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_module_that_refuses_before_the_game_falls_back_to_the_keys_with_their_preflight() {
        let (path, game) = fake("off", false);
        let dir = std::env::temp_dir().join(format!("mcwk{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut journal = Journal::open(&dir.join("clock-actions.jsonl")).unwrap();
        let args = crate::exec_loop::speed_args(&json!({"speed": 2}), "run", 7, "lease");
        let (answer, preflights, keys, _) = write(args, &path, &game, &mut journal);
        assert_eq!(answer["route"], "keys");
        assert_eq!(
            preflights, 1,
            "the keys' preflight runs once the module fell back"
        );
        assert!(keys >= 1);
        assert!(game.posts.lock().unwrap().is_empty());
    }
}

#[cfg(test)]
mod save_resume_tests {
    use super::{restore_running, save_answer, Resume, ResumeIo};
    use crate::error::{Error, Result};
    use serde_json::json;

    /// A game clock: paused flag and hour; the hour moves while unpaused. `key_works` / `module_works` say whether
    /// each route unpauses.
    struct Fake {
        paused: bool,
        hour: i32,
        stalled: bool,
        key_works: bool,
        module: Option<bool>,
        keys: u32,
        modules: u32,
    }
    impl ResumeIo for Fake {
        fn clock(&mut self) -> Option<(bool, i32)> {
            Some((self.paused, self.hour))
        }
        fn key(&mut self) -> Result<()> {
            self.keys += 1;
            if self.key_works {
                self.paused = false;
            }
            Ok(())
        }
        fn module(&mut self) -> Option<Result<()>> {
            let works = self.module?;
            self.modules += 1;
            if works {
                self.paused = false;
                Some(Ok(()))
            } else {
                Some(Err(Error::new("clock_refused", "no")))
            }
        }
        fn wait(&mut self, _ms: u64) {
            if !self.paused && !self.stalled {
                self.hour += 1;
            }
        }
    }
    fn fake(paused: bool, key_works: bool, module: Option<bool>) -> Fake {
        Fake {
            paused,
            hour: 9000,
            stalled: false,
            key_works,
            module,
            keys: 0,
            modules: 0,
        }
    }

    /// The ladder bed's 1937.02.02 save: the reply carried no `resumed` (the game read "not running" on one torn
    /// read) while the call's own guard read it running before and paused after; the game stood paused 50 minutes.
    fn recorded_reply() -> serde_json::Value {
        json!({"directory": "save games", "escapes": 0, "saved": "GER_1937_02_02_11.hoi4", "tries": 1})
    }

    #[test]
    fn a_save_that_found_the_game_running_leaves_it_running_or_says_left_paused() {
        // the key unpauses: running, proven by the hour moving
        let mut f = fake(true, true, Some(true));
        assert_eq!(restore_running(&mut f), Resume::Running { route: "key" });
        let ok = save_answer(
            recorded_reply(),
            Some(true),
            Some(Resume::Running { route: "key" }),
        )
        .unwrap();
        assert_eq!(ok["resumed"], json!(true));
        // the key is swallowed: the module's clock write is the fallback
        let mut f = fake(true, false, Some(true));
        assert_eq!(restore_running(&mut f), Resume::Running { route: "module" });
        assert_eq!((f.keys, f.modules), (1, 1));
        // neither route: an error naming left_paused, never a quiet success
        let mut f = fake(true, false, None);
        let r = restore_running(&mut f);
        assert!(matches!(r, Resume::LeftPaused { .. }));
        let e = save_answer(recorded_reply(), Some(true), Some(r)).unwrap_err();
        assert_eq!(e.code, "left_paused");
        assert_eq!(e.data.as_ref().unwrap()["left_paused"], json!(true));
        assert!(e.message.contains("GER_1937_02_02_11.hoi4"));
        // the save never paused it: nothing pressed
        let mut f = fake(false, true, Some(true));
        assert_eq!(restore_running(&mut f), Resume::Running { route: "none" });
        assert_eq!((f.keys, f.modules), (0, 0));
        // unpaused but the clock does not move: not proven running
        let mut f = fake(false, true, Some(true));
        f.stalled = true;
        assert!(matches!(restore_running(&mut f), Resume::LeftPaused { .. }));
        // every tool: a pause of ours the key did not undo is named; a restored one or the player's is not
        use crate::pause_guard::Verdict;
        let left = Verdict {
            before: Some(false),
            after: Some(true),
            ours: true,
            restored: Some(false),
        };
        assert!(super::pause_left_by_us(&left).is_some());
        assert!(super::pause_left_by_us(&Verdict {
            restored: Some(true),
            ..left
        })
        .is_none());
        assert!(super::pause_left_by_us(&Verdict {
            ours: false,
            restored: None,
            ..left
        })
        .is_none());
        let e = super::left_paused_error("hoi4_research_start", Ok(json!({"started": "x"})), "w");
        assert_eq!(
            (
                e.code,
                e.data.as_ref().unwrap()["answer"]["started"].clone()
            ),
            ("left_paused", json!("x"))
        );
        // a game found paused stays as it was; a clock never read cleanly is said, not guessed
        assert!(save_answer(recorded_reply(), Some(false), None)
            .unwrap()
            .get("resumed")
            .is_none());
        assert_eq!(
            save_answer(recorded_reply(), None, None).unwrap()["pause_before_unknown"],
            json!(true)
        );
    }
}

impl MacClock {
    /// `hoi4_army_move` through `Control` or the module lane (order_lane.rs): on the lane every input step refuses
    /// (`order_lane::needs_input`) before anything is sent, so the order goes through `Control` instead.
    fn order_army_move(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        let preflight = || {
            if lane {
                Err(order_lane::needs_input())
            } else {
                self.keys.preflight()
            }
        };
        let _ = name;
        allowed(
            args,
            &[
                "army",
                "state_id",
                "province_id",
                "halt",
                "divisions",
                "hold",
                "request_id",
                "lease_token",
            ],
        )?;
        let army = string(args, "army")?;
        let hold = args.get("hold").and_then(Value::as_bool) == Some(true);
        if hold && args.get("divisions").is_none() {
            return Err(Error::new(
                "invalid_arguments",
                "hold takes the named divisions off their battle-plan orders: give divisions",
            ));
        }
        // Some divisions of the army (ids as hoi4_armies lists them), not all of it.
        let only: Option<Vec<String>> = match args.get("divisions") {
            None => None,
            Some(v) => Some(
                v.as_array()
                    .filter(|a| !a.is_empty() && a.len() <= 48)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect::<Vec<_>>()
                    })
                    .filter(|ids| !ids.is_empty())
                    .ok_or_else(|| {
                        Error::new(
                            "invalid_arguments",
                            "divisions must be 1..48 division ids (as hoi4_armies lists them)",
                        )
                    })?,
            ),
        };
        if only.is_some()
            && (args.get("province_id").is_none()
                || args.get("halt").and_then(Value::as_bool) == Some(true))
        {
            return Err(Error::new(
                "invalid_arguments",
                "divisions takes a province_id (and state_id) and no halt",
            ));
        }
        // halt: the unit panel's halt control for the whole army (no target).
        if args.get("halt").and_then(Value::as_bool) == Some(true) {
            if args.get("state_id").is_some() || args.get("province_id").is_some() {
                return Err(Error::new(
                    "invalid_arguments",
                    "halt takes no state_id or province_id",
                ));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let observed = guard.observe(process)?;
            let epoch = observed.epoch;
            authority.authorize(token, &epoch)?;
            let marching = || -> Result<(usize, usize)> {
                let ids = ui::read(process, |r, i| armies::army_division_ids(r, i, army))?;
                let headings = ui::read(process, armies::division_headings)?;
                let at = ui::read(process, armies::division_provinces)?;
                Ok((armies::marching(&headings, &at, &ids), ids.len()))
            };
            let (before, total) = marching()?;
            let retry = actions.receipt_exists(id);
            let action = json!({"kind":"army_halt","army":army});
            if !retry && before == 0 {
                return Ok(json!({"receipt": {"status": "Verified", "action": action,
                    "detail": {"army": army, "divisions": total, "marching_before": 0,
                        "marching": 0,
                        "note": "no division of the army holds a march order: nothing was sent"}}}));
            }
            if !retry {
                preflight()?;
            }
            let keys = &self.keys;
            // The halt button was clicked while shown: the game keeps each division's last
            // heading, so the click itself is the evidence (organisation recovers after it,
            // live).
            let clicked = std::cell::Cell::new(false);
            let mut settle = || {
                let (now, total) = marching()?;
                let detail = json!({"army":army,"divisions":total,"marching_before":before,"marching":now,
                    "halt_button_clicked":clicked.get()});
                Ok(if clicked.get() || now < before || now == 0 {
                    journal::Outcome::Reached(detail)
                } else if retry {
                    journal::Outcome::Diverged(detail)
                } else {
                    journal::Outcome::Unchanged(detail)
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                clicked.set(armies::halt(process, keys, army)?);
                Ok(())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt}));
        }
        let state = args
            .get("state_id")
            .and_then(Value::as_i64)
            .filter(|v| (1..4096).contains(v))
            .ok_or_else(|| Error::new("invalid_arguments", "state_id must be 1..4095"))?
            as i32;
        // A single province of the state (an enemy-held one inside an own state, a port):
        // the order goes there and the readback watches that province.
        let province = match args.get("province_id") {
            None => None,
            Some(v) => Some(
                v.as_i64()
                    .filter(|v| (1..30000).contains(v))
                    .ok_or_else(|| {
                        Error::new("invalid_arguments", "province_id must be 1..29999")
                    })? as i32,
            ),
        };
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let observed = guard.observe(process)?;
        let epoch = observed.epoch;
        authority.authorize(token, &epoch)?;
        let game_dir = mapdata::game_dir(&epoch.game.exe)?;
        // live F35: a state without a province goes to its best victory point not ours, else the
        // province not ours nearest the army (whole-army move only; recorded as action.province_chosen)
        let mut province_chosen = Value::Null;
        let province = match (province, &only) {
            (None, None) => {
                let chosen = move_default_province(process, &game_dir, state, army);
                if let Some((p, why)) = chosen {
                    province_chosen = json!({"province": p, "why": why});
                }
                chosen.map(|c| c.0)
            }
            (p, _) => p,
        };
        let wanted = match province {
            Some(p) => {
                if !mapdata::state_provinces(&game_dir, state)?.contains(&p) {
                    return Err(Error::new(
                        "invalid_arguments",
                        format!("Province {p} is not in state {state}"),
                    ));
                }
                vec![p]
            }
            None => mapdata::state_provinces(&game_dir, state)?,
        };
        if let (Some(ids), Some(p)) = (&only, province) {
            let members = ui::read(process, |r, i| armies::army_division_ids(r, i, army))?;
            if let Some(stray) = ids.iter().find(|d| !members.contains(d)) {
                return Err(Error::new(
                    "invalid_target",
                    format!("Division {stray} is not in {army} (ids as hoi4_armies lists them)"),
                ));
            }
            // review 1210 S2-3: per division, so the verdict counts only those not already there or on the way
            let placed = || -> Result<(std::collections::BTreeSet<String>, std::collections::BTreeSet<String>)> {
                let headings = ui::read(process, armies::division_headings)?;
                let at = ui::read(process, armies::division_provinces)?;
                let on_way = ids
                    .iter()
                    .filter(|d| headings.get(*d) == Some(&p))
                    .cloned()
                    .collect();
                // standing there and not marching away (live 115)
                let there = ids
                    .iter()
                    .filter(|d| {
                        at.get(*d).copied().flatten() == Some(p)
                            && headings.get(*d).is_none_or(|h| *h == 0 || *h == p)
                    })
                    .cloned()
                    .collect();
                Ok((on_way, there))
            };
            let count = || -> Result<(usize, usize)> {
                let (a, b) = placed()?;
                Ok((a.len(), b.len()))
            };
            let before_placed: std::collections::BTreeSet<String> = placed()
                .map(|(a, b)| a.union(&b).cloned().collect())
                .unwrap_or_default();
            let retry = actions.receipt_exists(id);
            // live round 22 (w23l3): a standing order (area defence, front) walks a division it holds back to its
            // place when the move ends; hold takes the named divisions off their orders first, as the plan
            // bar's unassign does (orders2.unassign, the UI's flags: not out of the army, the army group's
            // orders too), read back: plan_order 0
            // review 1210 S2-4: the unassign is part of the action: it runs in dispatch, after the intent record
            let unassigned: std::cell::RefCell<Option<Value>> = std::cell::RefCell::new(None);
            let still_held = hold
                && !retry
                && ui::read(process, armies::division_orders)
                    .map(|o| !held_by_order(ids, &o).is_empty())
                    .unwrap_or(true);
            let mut action = json!({"kind":"army_move","army":army,"state_id":state,
                "province_id":p,"divisions":ids});
            if hold {
                action["hold"] = json!(true);
                // live case 7 (-zp): the intent row names the unassign that dispatch will post
                action["unassign_first"] = json!(still_held);
            }
            // each division's move by command (family move), the mouse path the fallback
            let mut move_route = inproc::route("move");
            let had_route = move_route.is_some();
            if !retry {
                let (on_way, there) = count().unwrap_or((0, 0));
                if on_way + there >= ids.len() && !still_held {
                    // live F38 (w19b): a re-send to divisions already marching there is a no-op, said so
                    let headings = ui::read(process, armies::division_headings).unwrap_or_default();
                    return Ok(already_ordered(
                        action,
                        army,
                        ids,
                        (on_way, there),
                        &headings,
                    ));
                }
                if !had_route {
                    preflight()?;
                }
            }
            let keys = &self.keys;
            let mut settle = || {
                let (way_ids, there_ids) = placed()?;
                let (on_way, there) = (way_ids.len(), there_ids.len());
                let mut detail = json!({"army":army,"state_id":state,"province_id":p,
                    "divisions":ids.len(),"divisions_heading":on_way,"divisions_there":there});
                // live F38 (w19b): a move that did not take names each division left behind and why
                if (on_way + there) < ids.len() {
                    let headings = ui::read(process, armies::division_headings).unwrap_or_default();
                    let at = ui::read(process, armies::division_provinces).unwrap_or_default();
                    let orders = ui::read(process, armies::division_orders).ok();
                    detail["not_moved"] = not_moved(ids, p, &headings, &at, orders.as_ref());
                }
                // live case 7 (-zp): the receipt and the outcome row carry the unassign dispatch posted
                if let Some(u) = unassigned.borrow().as_ref() {
                    detail["unassigned"] = u.clone();
                }
                // Most of them on the way counts: a division that takes no order is reported
                // in the counts and does not hold the others back. review 1210 S2-3: only the
                // divisions sent by this call count (one already marching there proves nothing).
                let sent = ids.iter().filter(|d| !before_placed.contains(*d));
                let (sent_n, moved_n) = sent.fold((0, 0), |(n, m), d| {
                    (
                        n + 1,
                        m + usize::from(way_ids.contains(d) || there_ids.contains(d)),
                    )
                });
                Ok(match readback::moved(sent_n, moved_n) {
                    settle::Verdict::Reached => journal::Outcome::Reached(detail),
                    _ if retry => journal::Outcome::Diverged(detail),
                    v => v.outcome(detail),
                })
            };
            let mut move_reply = None;
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if still_held {
                    *unassigned.borrow_mut() = Some(unassign_divisions(process, army, ids)?);
                }
                let at = ui::read(process, armies::division_provinces).unwrap_or_default();
                let away = ui::read(process, armies::division_headings).unwrap_or_default();
                let pending: Vec<String> = ids
                    .iter()
                    .filter(|d| {
                        at.get(*d).copied().flatten() != Some(p)
                            || away.get(*d).is_some_and(|h| *h != 0 && *h != p)
                    })
                    .cloned()
                    .collect();
                let mut posted = (Vec::new(), BTreeMap::new());
                move_reply = module_in_process(&mut move_route, |ch| {
                    let headings = ui::read(process, armies::division_headings)?;
                    let left = inproc_moves::pending(&pending, &headings, &at, p, &[p]);
                    if left.is_empty() {
                        return Ok(inproc::Routed::Gui);
                    }
                    let ptrs = ui::read(process, |r, i| armies::division_ptrs(r, i, &left))?;
                    posted = (left, headings);
                    Ok(inproc_moves::move_divisions(ch, &ptrs, p))
                })?;
                if move_reply.is_some() {
                    inproc_moves::after_post(
                        || ui::read(process, armies::division_headings),
                        &posted.1,
                        &posted.0,
                        p,
                        &[p],
                    );
                    return Ok(());
                }
                if had_route {
                    preflight()?;
                }
                armies::move_divisions(process, keys, army, &pending, state, p)
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            let mut answer = with_inproc(receipt, move_reply);
            if let Some(u) = unassigned.into_inner() {
                answer["unassigned"] = u;
            }
            return Ok(answer);
        }
        let heading = || ui::read(process, |r, i| armies::heading_for(r, i, army, &wanted));
        let retry = actions.receipt_exists(id);
        let action = move_action(army, state, province, province_chosen);
        // Already on its way there or already standing there, every division: no input at all
        // (w24: the same three Somaliland provinces were ordered 17 times, each a card click,
        // a Find view and a right click). While some division does neither, the order is
        // sent: half an army marching left the other half without it (live).
        // the army's divisions ordered by command (family move), the mouse path the fallback
        let mut move_route = inproc::route("move");
        let had_route = move_route.is_some();
        if !retry {
            let (on_way, total) = heading().unwrap_or((0, 0));
            let ids =
                ui::read(process, |r, i| armies::army_division_ids(r, i, army)).unwrap_or_default();
            let at = ui::read(process, armies::division_provinces).unwrap_or_default();
            let away = ui::read(process, armies::division_headings).unwrap_or_default();
            let standing = ids
                .iter()
                .filter(|d| {
                    at.get(*d)
                        .copied()
                        .flatten()
                        .is_some_and(|p| wanted.contains(&p))
                        && away.get(*d).is_none_or(|h| *h == 0 || wanted.contains(h))
                })
                .count();
            if total > 0 && on_way + standing >= total {
                return Ok(json!({"receipt": {"status": "Verified", "action": action,
                    "detail": {"army": army, "divisions": total, "divisions_heading": on_way,
                        "divisions_there": standing,
                        "note": "already heading or standing there: nothing was sent"}}}));
            }
            if !had_route {
                preflight()?;
            }
        }
        let keys = &self.keys;
        // A move by sea or a long route first heads for the embarkation port or the next
        // leg, not the target state (seen live: home divisions sailed while the receipt said
        // NotApplied). New headings on the divisions count as the move having started.
        let headings_before =
            ui::read(process, |r, i| armies::headings(r, i, army)).unwrap_or_default();
        // Where each division stood: a division that stood in a province and no longer does
        // has started (live, x3: a division ordered from its port to Eritrea was
        // at sea before the receipt read it, so the in-port check below missed it).
        let provinces_before = ui::read(process, armies::division_provinces).unwrap_or_default();
        let mut settle = || {
            let (now, total) = match heading() {
                Ok(v) => v,
                // No such army: nothing can have moved (settles a journal a typo left open).
                Err(e) if e.code == "invalid_target" => {
                    return Ok(journal::Outcome::TargetAbsent(
                        json!({"army":army,"state_id":state,"error":e.message}),
                    ))
                }
                Err(e) => return Err(e),
            };
            let after = ui::read(process, |r, i| armies::headings(r, i, army))?;
            let left_province = || {
                let at = ui::read(process, armies::division_provinces).unwrap_or_default();
                let ids = ui::read(process, |r, i| armies::army_division_ids(r, i, army))
                    .unwrap_or_default();
                ids.iter().any(|id| {
                    provinces_before
                        .get(id)
                        .copied()
                        .flatten()
                        .is_some_and(|p| at.get(id).copied().flatten() != Some(p))
                })
            };
            let started = (after.len() == headings_before.len()
                && after
                    .iter()
                    .zip(&headings_before)
                    .filter(|(a, b)| **a != 0 && a != b)
                    .count()
                    > 0)
                || (now == 0 && left_province());
            // A sea transfer leaves a division standing in its port with its heading
            // unchanged until it lands (live: Sicily to Tripoli sailed while every
            // read said nothing moved). With every division in an own port and the target
            // in another state, the order is reported as an unverified sea transfer.
            let in_ports = !started && now == 0 && {
                let ports = ui::read(process, naval::naval_base_provinces).unwrap_or_default();
                let at = ui::read(process, armies::division_provinces).unwrap_or_default();
                let ids: Vec<String> =
                    ui::read(process, |r, i| armies::army_division_ids(r, i, army))
                        .unwrap_or_default();
                !ids.is_empty()
                    && ids.iter().all(|id| {
                        at.get(id)
                            .copied()
                            .flatten()
                            .is_some_and(|p| ports.contains(&p) && !wanted.contains(&p))
                    })
            };
            // THE ORDER'S DESTINATION, NOT ITS FIRST LEG: a long route or a
            // crossing heads first for a port or the next leg; the movement path's last
            // province (F67) says where the march ends. None: the path is not mapped on
            // this build.
            let ids_now =
                ui::read(process, |r, i| armies::army_division_ids(r, i, army)).unwrap_or_default();
            let by_path = ui::read(process, armies::division_path_ends)
                .ok()
                .map(|ends| {
                    ids_now
                        .iter()
                        .filter(|d| ends.get(*d).is_some_and(|p| wanted.contains(p)))
                        .count()
                });
            let now = now.max(by_path.unwrap_or(0));
            let elsewhere = now == 0 && started;
            let mut detail = json!({"army":army,"state_id":state,"divisions_heading":now,"divisions":total,
                "under_way_by_other_route":elsewhere,
                "sea_transfer_unverified":in_ports,
                "divisions_heading_by_path":by_path,
                "note":if in_ports {"every division waits in an own port: a sea transfer shows no heading until it lands; check hoi4_armies after the crossing days instead of repeating the order"} else {""}});
            if elsewhere {
                // what was seen, for the caller's next order
                let at = ui::read(process, armies::division_provinces).unwrap_or_default();
                let ids = ui::read(process, |r, i| armies::army_division_ids(r, i, army))
                    .unwrap_or_default();
                detail["headings_before"] = json!(headings_before);
                detail["headings_after"] = json!(after);
                detail["provinces"] = json!(ids
                    .iter()
                    .map(|d| at.get(d).copied().flatten())
                    .collect::<Vec<_>>());
                detail["note"] = json!("divisions moved but none heads for the target state: not confirmed as this order's move; read hoi4_armies and order again");
            }
            Ok(match move_settled(now, in_ports, retry) {
                MoveSettled::Reached => journal::Outcome::Reached(detail),
                MoveSettled::Diverged => journal::Outcome::Diverged(detail),
                MoveSettled::Unchanged => journal::Outcome::Unchanged(detail),
            })
        };
        let mut move_reply = None;
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            let mut posted = (Vec::new(), BTreeMap::new());
            let mut posted_to = 0;
            move_reply = module_in_process(&mut move_route, |ch| {
                let to = match province {
                    Some(p) => Some(p),
                    None => {
                        let ports =
                            ui::read(process, naval::naval_base_provinces).unwrap_or_default();
                        let victory = mapdata::state_victory_points(&game_dir)?;
                        inproc_moves::state_target(
                            &wanted,
                            &ports,
                            victory.get(&state).map(Vec::as_slice).unwrap_or(&[]),
                        )
                    }
                };
                let Some(to) = to else {
                    return Ok(inproc::Routed::Gui);
                };
                let ids = ui::read(process, |r, i| armies::army_division_ids(r, i, army))?;
                let headings = ui::read(process, armies::division_headings)?;
                let at = ui::read(process, armies::division_provinces)?;
                let left = inproc_moves::pending(&ids, &headings, &at, to, &wanted);
                if left.is_empty() {
                    return Ok(inproc::Routed::Gui);
                }
                let ptrs = ui::read(process, |r, i| armies::division_ptrs(r, i, &left))?;
                posted = (left, headings);
                posted_to = to;
                Ok(inproc_moves::move_divisions(ch, &ptrs, to))
            })?;
            if move_reply.is_some() {
                inproc_moves::after_post(
                    || ui::read(process, armies::division_headings),
                    &posted.1,
                    &posted.0,
                    posted_to,
                    &wanted,
                );
                return Ok(());
            }
            if had_route {
                preflight()?;
            }
            armies::move_to(process, keys, army, state, province)
        };
        let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
        Ok(with_inproc(receipt, move_reply))
    }
}

impl MacClock {
    /// `hoi4_army_detach` through `Control` or the module lane (order_lane.rs): on the lane every input step refuses
    /// (`order_lane::needs_input`) before anything is sent, so the order goes through `Control` instead.
    fn order_army_detach(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        let preflight = || {
            if lane {
                Err(order_lane::needs_input())
            } else {
                self.keys.preflight()
            }
        };
        let _ = name;
        allowed(
            args,
            &["army", "divisions", "into", "request_id", "lease_token"],
        )?;
        // without `army`: divisions outside any army (fresh from training) join `into`, in
        // process only (the units family; the mouse path selects through an army card)
        let loose = args.get("army").is_none();
        let army = if loose { "" } else { string(args, "army")? };
        let into = args.get("into").and_then(Value::as_str);
        for v in (!loose).then_some(army).into_iter().chain(into) {
            if v.is_empty() || v.len() > 128 || v.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid army name"));
            }
        }
        if into == Some(army) {
            return Err(Error::new("invalid_arguments", "into is the same army"));
        }
        if loose && into.is_none() {
            return Err(Error::new(
                "invalid_arguments",
                "without army (divisions outside any army) `into` names the army they join",
            ));
        }
        let ids: Vec<String> = args
            .get("divisions")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .filter(|v: &Vec<String>| !v.is_empty() && v.len() <= 18)
            .ok_or_else(|| Error::new("invalid_arguments", "divisions: 1..18 division ids"))?;
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let epoch = guard.observe(process)?.epoch;
        authority.authorize(token, &epoch)?;
        let mut units_route = inproc::route("units");
        let had_route = units_route.is_some();
        if loose && !had_route {
            return Err(Error::new(
                "capability_unavailable",
                "Divisions outside any army join an army by command only (the units family of the in-process module is not on); hoi4_army_gather takes them through the alert",
            ));
        }
        if !actions.receipt_exists(id) && !had_route {
            preflight()?;
        }
        let action = json!({"kind":"army_detach","army":army,"divisions":ids,"into":into});
        let keys = &self.keys;
        let moved_to = std::cell::RefCell::new(into.map(str::to_string));
        // posted in process with a deferred verdict: the command runs on a later frame, so the post's own look
        // reads nothing (a later look judges the noted membership, membership_judge.rs)
        let noted = std::cell::Cell::new(false);
        let mut settle = || {
            if noted.get() {
                return Ok(journal::Outcome::Unknown);
            }
            let view = armies::armies(process)?;
            let army_of = |d: &str| -> Option<String> {
                view["armies"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find_map(|a| {
                        a["divisions"]
                            .as_array()
                            .is_some_and(|v| v.iter().any(|x| x.as_str() == Some(d)))
                            .then(|| a["army"].as_str().unwrap_or("").to_string())
                    })
            };
            let now: Vec<Option<String>> = ids.iter().map(|d| army_of(d)).collect();
            let left = view["armies"].as_array().and_then(|list| {
                list.iter()
                    .find(|a| a["army"].as_str() == Some(army))
                    .map(|a| a["division_count"].as_u64().unwrap_or(0))
            });
            let detail = detach_detail(army, &ids, &now, (!loose).then_some(left));
            let all_out = now
                .iter()
                .all(|a| a.as_deref().is_some_and(|a| a != army && !a.is_empty()));
            let same = now.windows(2).all(|w| w[0] == w[1]);
            let target_ok = moved_to
                .borrow()
                .as_deref()
                .is_none_or(|t| now.first().and_then(|a| a.as_deref()) == Some(t));
            Ok(if all_out && same && target_ok {
                journal::Outcome::Reached(detail)
            } else if now.iter().all(|a| {
                if loose {
                    a.is_none()
                } else {
                    a.as_deref() == Some(army)
                }
            }) {
                journal::Outcome::Unchanged(detail)
            } else {
                journal::Outcome::Diverged(detail)
            })
        };
        let mut units_reply = None;
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            // in process = one command (a new army of these divisions, or Assign into `into`)
            units_reply = module_in_process(&mut units_route, |ch| {
                let divs = if loose {
                    let view = armies::armies(process)?;
                    let pool: Vec<&str> = view["unassigned"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    if let Some(d) = ids.iter().find(|d| !pool.contains(&d.as_str())) {
                        return Err(Error::new(
                            "invalid_target",
                            format!("Division {d} is not outside an army (hoi4_armies unassigned)"),
                        ));
                    }
                    ui::read(process, |r, i| armies::division_ptrs(r, i, &ids))?
                } else {
                    ui::read(process, |r, i| {
                        armies::detach_targets(r, i, army, &ids, into.is_some())
                    })?
                };
                Ok(match into {
                    Some(t) => {
                        let g = ui::read(process, |r, i| armies::group_address(r, i, t))?;
                        inproc_units::transfer(ch, g, &divs)
                    }
                    None => inproc_units::new_army(ch, &divs),
                })
            })?;
            if units_reply.is_some() {
                if crate::image::verdict_mode() == crate::image::VerdictMode::Defer {
                    crate::image::note_expect(membership_judge::expect(army, &ids, into, loose));
                    noted.set(true);
                }
                return Ok(());
            }
            if had_route {
                preflight()?;
            }
            let name = armies::detach(process, keys, army, &ids, into)?;
            *moved_to.borrow_mut() = Some(name);
            Ok(())
        };
        let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
        Ok(with_inproc(receipt, units_reply))
    }
}

impl MacClock {
    /// `hoi4_army_plan` through `Control` or the module lane (order_lane.rs): on the lane every input step refuses
    /// (`order_lane::needs_input`) before anything is sent, so the order goes through `Control` instead.
    fn order_army_plan(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        let preflight = || {
            if lane {
                Err(order_lane::needs_input())
            } else {
                self.keys.preflight()
            }
        };
        let _ = name;
        allowed(
            args,
            &[
                "army",
                "execute",
                "mode",
                "clear_orders",
                "delete_order",
                "assign",
                "distribute",
                "request_id",
                "lease_token",
            ],
        )?;
        let army = string(args, "army")?;
        if army.is_empty() || army.len() > 128 || army.chars().any(char::is_control) {
            return Err(Error::new("invalid_arguments", "Invalid army name"));
        }
        // divisions onto one order (assign) or the group's divisions over its fronts (distribute),
        // through the module (family orders2, the plan bar's assign); each goes alone. No mouse path: a refusal
        // says the family is not usable.
        let assign = args.get("assign").filter(|v| !v.is_null());
        let distribute = args
            .get("distribute")
            .filter(|v| !v.is_null() && **v != Value::Bool(false));
        if assign.is_some() || distribute.is_some() {
            if (assign.is_some() && distribute.is_some())
                || ["execute", "mode", "clear_orders", "delete_order"]
                    .iter()
                    .any(|k| args.get(*k).is_some())
            {
                return Err(Error::new(
                    "invalid_arguments",
                    "assign and distribute go alone (no execute, mode, clear_orders or delete_order)",
                ));
            }
            let parsed = plan_assign_args(assign, distribute)?;
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let dir = mapdata::game_dir(&epoch.game.exe)?;
            let mut route = inproc::route("orders2").ok_or_else(|| {
                Error::new(
                    "inproc_refused",
                    format!(
                        "assigning divisions to an order goes by command (in-process family orders2), which is not usable here{}",
                        inproc::os_unavailable().map(|r| format!(": {r}")).unwrap_or_default()
                    ),
                )
            })?;
            let retry = actions.receipt_exists(id);
            let action =
                json!({"kind":"army_plan","army":army,"assign":assign,"distribute":distribute});
            let expected: std::cell::RefCell<BTreeMap<i32, std::collections::BTreeSet<u64>>> =
                std::cell::RefCell::new(BTreeMap::new());
            let report: std::cell::RefCell<Value> = std::cell::RefCell::new(Value::Null);
            let moved: std::cell::RefCell<std::collections::BTreeSet<u64>> =
                std::cell::RefCell::new(std::collections::BTreeSet::new());
            // review 1210 S1-2: the in-process post's instant (an unchanged plan right after it is not yet a verdict)
            let ip_posted: std::cell::Cell<Option<std::time::Instant>> = std::cell::Cell::new(None);
            // live F66 (-zq): the game's Assign moves a division of an army outside the order's group into the
            // group's least-loaded army (0x1009329a0 -> 0x100959f10), as the UI's assign does: said, not refused
            let named: Vec<String> = assign
                .and_then(|a| a["divisions"].as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|d| d.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let armies_before = if named.is_empty() {
                None
            } else {
                ui::read(process, |r, i| armies::division_army_names(r, i, &named)).ok()
            };
            let settle_read = || {
                let counts = ui::read(process, |r, i| armies::order_divisions(r, i, army))?;
                let army_changed = armies_before.as_ref().and_then(|b| {
                    ui::read(process, |r, i| armies::division_army_names(r, i, &named))
                        .ok()
                        .map(|a| armies::army_changes(b, &a))
                });
                let now = ui::read(process, |r, i| armies::order_division_set(r, i, army))?;
                let want = expected.borrow();
                let early = ip_posted
                    .get()
                    .is_some_and(|t| t.elapsed() < inproc::IPC_SETTLE);
                let (verdict, short) = readback::assigned(&want, &moved.borrow(), &now, early);
                let detail = json!({"army":army,
                    "divisions_per_order":serde_json::to_value(&counts).unwrap_or_default(),
                    "wanted":want.iter().map(|(o, s)| (o.to_string(), s.len())).collect::<BTreeMap<_, _>>(),
                    "short":short,"in_process":report.borrow().clone(),"army_changed":army_changed});
                if !retry {
                    plan_judge::note(
                        json!({"kind": plan_judge::KIND, "tool": "army_plan_assign", "army": army,
                        "want": plan_judge::sets_value(&want), "moved": moved.borrow().iter().collect::<Vec<_>>(),
                        "named": named, "armies_before": armies_before}),
                    );
                }
                Ok(match verdict {
                    Some(settle::Verdict::Reached) if retry => journal::Outcome::Reached(detail),
                    _ if retry => journal::Outcome::Unknown,
                    Some(v) => v.outcome(detail),
                    None => journal::Outcome::Unknown,
                })
            };
            let mut settle = || settle_read().map(|o| settle::after_post(ip_posted.get(), o));
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let (rep, want, moving) = match &parsed {
                    PlanAssign::Order {
                        order,
                        divisions,
                        count,
                    } => assign_order_in_process(
                        process,
                        &mut route,
                        army,
                        &dir,
                        *order,
                        divisions.as_deref(),
                        *count,
                    )?,
                    PlanAssign::Distribute { weights } => {
                        distribute_in_process(process, &mut route, army, &dir, weights)?
                    }
                };
                *report.borrow_mut() = rep;
                *expected.borrow_mut() = want;
                *moved.borrow_mut() = moving;
                ip_posted.set(Some(std::time::Instant::now()));
                Ok(())
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            let rep = report.borrow().clone();
            return Ok(json!({"receipt":receipt,"in_process":rep}));
        }
        // ONE order deleted (the bar's delete tool, then a click on the order's arrow): the
        // front and the other orders stay. Alone, it is the whole call.
        if let Some(order) = args.get("delete_order").filter(|v| !v.is_null()) {
            let order = order
                .as_i64()
                .and_then(|o| i32::try_from(o).ok())
                .filter(|o| *o > 0)
                .ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "delete_order must be an order id from the army's plan read-back",
                    )
                })?;
            if args.get("execute").is_some()
                || args.get("mode").is_some()
                || args.get("clear_orders").is_some()
            {
                return Err(Error::new(
                    "invalid_arguments",
                    "delete_order goes alone (no execute, mode or clear_orders)",
                ));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let retry = actions.receipt_exists(id);
            // bridge c9 slice 3: the order deleted by orders.delete (the bar's delete tool's own command) when
            // the orders family is usable; the delete tool's clicks stay the fallback
            let mut inproc_route = if retry {
                None
            } else {
                inproc::route_unproven("orders")
            };
            // live F17 (w8/f17_delete.json): the delete tool's clicks never removed an offensive in the
            // game (twice, two click points); one order is deleted only by the game's own command in process
            if !retry {
                delete_route_required(inproc_route.is_some())?;
            }
            // live F16 (fs/s6.json): an id not in the plan settled as Verified (the id is absent, so the
            // read-back "reached" it); it is refused before anything is posted or clicked
            if !retry {
                let ids = ui::read(process, |r, i| armies::order_ids(r, i, army))?;
                delete_target(&ids, army, order)?;
            }
            let action = json!({"kind":"army_plan","army":army,"delete_order":order});
            let sent: std::cell::RefCell<Option<Value>> = std::cell::RefCell::new(None);
            let mut settle = || {
                let ids = ui::read(process, |r, i| armies::order_ids(r, i, army))?;
                let mut detail = json!({"army":army,"order":order,"orders_left":ids.len()});
                if let Some(d) = sent.borrow().as_ref() {
                    detail["delete"] = d.clone();
                }
                if !retry {
                    plan_judge::note(
                        json!({"kind": plan_judge::KIND, "tool": "army_plan_delete", "army": army,
                        "order": order}),
                    );
                }
                Ok(if !ids.contains(&order) {
                    journal::Outcome::Reached(detail)
                } else if retry {
                    journal::Outcome::Unknown
                } else {
                    journal::Outcome::Unchanged(detail)
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let Some(ch) = inproc_route.as_mut() else {
                    return delete_route_required(false);
                };
                match delete_in_process(process, ch, army, order)? {
                    Some(reply) => {
                        *sent.borrow_mut() = Some(json!({"in_process":reply}));
                        Ok(())
                    }
                    None => Err(Error::new(
                        "inproc_refused",
                        format!("the module did not post the delete of order {order}; nothing was clicked"),
                    )),
                }
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt}));
        }
        // Every order of the army deleted (the bar's delete button, right click): alone,
        // it is the whole call.
        if args.get("clear_orders") == Some(&Value::Bool(true)) {
            if args.get("execute").is_some() || args.get("mode").is_some() {
                return Err(Error::new(
                    "invalid_arguments",
                    "clear_orders goes alone (no execute, no mode)",
                ));
            }
            let id = string(args, "request_id")?;
            let token = string(args, "lease_token")?;
            let epoch = guard.observe(process)?.epoch;
            authority.authorize(token, &epoch)?;
            let keys = &self.keys;
            let retry = actions.receipt_exists(id);
            // c10: every order deleted by the game's own delete command
            // in process (orders.delete, as delete_order) when the orders family is usable; the
            // bar's delete button only without the module
            let mut clear_route = if retry {
                None
            } else {
                inproc::route_unproven("orders")
            };
            if !retry && clear_route.is_none() {
                preflight()?;
            }
            let action = json!({"kind":"army_plan","army":army,"clear_orders":true});
            let clear_posted: std::cell::Cell<Option<std::time::Instant>> =
                std::cell::Cell::new(None);
            let mut settle = || {
                let left = ui::read(process, |r, i| armies::plan_nodes(r, i, army))?;
                let left_kinds =
                    ui::read(process, |r, i| armies::orders_left(r, i, army)).unwrap_or_default();
                let detail = json!({"army":army,"orders_left":left,"left":left_kinds});
                if !retry {
                    plan_judge::note(
                        json!({"kind": plan_judge::KIND, "tool": "army_plan_clear", "army": army}),
                    );
                }
                let o = if left == 0 {
                    journal::Outcome::Reached(detail)
                } else if retry {
                    journal::Outcome::Unknown
                } else {
                    journal::Outcome::Unchanged(detail)
                };
                Ok(settle::after_post(clear_posted.get(), o))
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                if let Some(ch) = clear_route.as_mut() {
                    // children before roots: an offensive's id dies with its front
                    let ids = ui::read(process, |r, i| armies::order_ids(r, i, army))?;
                    let mut posted = 0;
                    let mut last_error = None;
                    for &order in ids.iter().rev() {
                        match delete_in_process(process, ch, army, order) {
                            Ok(Some(_)) => posted += 1,
                            Ok(None) => {}
                            Err(e) => last_error = Some(e),
                        }
                    }
                    if posted > 0 {
                        clear_posted.set(Some(std::time::Instant::now()));
                    }
                    return match (posted, last_error) {
                        (0, Some(e)) => Err(e),
                        (0, None) if !ids.is_empty() => Err(Error::new(
                            "inproc_refused",
                            "the module posted no delete for the army's orders; nothing was clicked",
                        )),
                        _ => Ok(()),
                    };
                }
                armies::mode::clear_orders(process, keys, army)
            };
            let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
            return Ok(json!({"receipt":receipt}));
        }
        // The execution mode of the army's battle plans (careful, balanced, rush).
        let mode = match args.get("mode") {
            None => None,
            Some(v) => Some(v.as_str().and_then(armies::mode::index).ok_or_else(|| {
                Error::new(
                    "invalid_arguments",
                    "mode must be \"careful\", \"balanced\" or \"rush\"",
                )
            })?),
        };
        // With a mode, execute is optional: the mode alone only sets the mode.
        let run = match args.get("execute") {
            None if mode.is_some() => None,
            v => Some(v.and_then(Value::as_bool).ok_or_else(|| {
                Error::new(
                    "invalid_arguments",
                    "execute must be a boolean (it may be left out only when mode is given)",
                )
            })?),
        };
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let epoch = guard.observe(process)?.epoch;
        authority.authorize(token, &epoch)?;
        let keys = &self.keys;
        let mut mode_receipt = None;
        if let Some(wanted) = mode {
            // The mode is its own journalled action, sent before the execute or stop order
            // (request id <id>:mode when one follows). Only this dispatch's own readback
            // says what happened: the mode shows on the bar's buttons while the army is
            // selected, and no memory field of it is known.
            let mode_id = if run.is_some() {
                format!("{id}:mode")
            } else {
                id.to_string()
            };
            if !actions.receipt_exists(&mode_id) {
                preflight()?;
            }
            let action = json!({"kind":"army_plan","army":army,"mode":armies::mode::MODES[wanted]});
            let attempt: std::cell::RefCell<Option<armies::mode::Attempt>> =
                std::cell::RefCell::new(None);
            let mut settle = || {
                Ok(match attempt.borrow().as_ref() {
                    Some(done) => done.outcome(),
                    None => journal::Outcome::Unobservable,
                })
            };
            let mut dispatch = || {
                authority.authorize(token, &epoch)?;
                let mut done = armies::mode::set(process, keys, army, wanted);
                let error = done.error.take();
                *attempt.borrow_mut() = Some(done);
                error.map_or(Ok(()), Err)
            };
            let receipt = actions.execute(&mode_id, &epoch, action, &mut settle, &mut dispatch)?;
            if run.is_none() || receipt.status != journal::Status::Verified {
                return Ok(json!({"receipt":receipt}));
            }
            mode_receipt = Some(receipt);
        }
        let Some(run) = run else {
            return Err(Error::new(
                "invalid_arguments",
                "execute or mode is required",
            ));
        };
        let state = || ui::read(process, |r, i| armies::executing(r, i, army));
        // an execute is reached when the plan's attack orders run, not the card alone: an
        // arrow drawn on an executing front stays unexecuted under an executing card
        let idle = || {
            if run {
                ui::read(process, |r, i| armies::unexecuted_orders(r, i, army))
            } else {
                Ok(Vec::new())
            }
        };
        let retry = actions.receipt_exists(id);
        // an army abroad (volunteers) has no card in the bar: its execute or stop
        // goes by command (family orders: COrderExecuteCommand on the whole plan), never by
        // clicks on other cards looking for it (pr193a: 'Legion Condor executes its front'
        // answered "Army card not shown" six times from 1936.08 to 1937.01)
        let abroad = ui::read(process, |r, i| armies::abroad(r, i, army)).unwrap_or(false);
        let mut exec_route = if abroad {
            Some(inproc::route("orders").ok_or_else(|| {
                Error::new(
                    "army_abroad_no_card",
                    format!(
                        "{army} stands abroad (its divisions are in another country's list) and has no card in the bar; its plan is executed by command (in-process family orders), which is not usable here{}",
                        inproc::os_unavailable().map(|r| format!(": {r}")).unwrap_or_default()
                    ),
                )
            })?)
        } else {
            // c10: every army's execute/stop goes by command when the
            // live-passed orders family is routable (COrderExecuteCommand, as for an army
            // abroad); the card button only when the module is not there
            inproc::route("orders")
        };
        if !retry && exec_route.is_none() {
            preflight()?;
        }
        let action = json!({"kind":"army_plan","army":army,"execute":run});
        let module_reply: std::cell::RefCell<Value> = std::cell::RefCell::new(Value::Null);
        // review 1210 S1-2: the in-process post's instant (an unchanged plan right after it is not yet a verdict)
        let ip_posted: std::cell::Cell<Option<std::time::Instant>> = std::cell::Cell::new(None);
        let settle_read = || {
            let now = state()?;
            let unexecuted = if now == run { idle()? } else { Vec::new() };
            // live F30: an order holding no divisions is started by no button: it does not hold the execute back;
            // it is named (plan_order_without_divisions) so the executor can assign or drop it
            let (unexecuted, empty) = split_unexecuted(unexecuted);
            let mut detail = plan_detail(army, now, &unexecuted, &empty);
            // per root front: whether it and each offensive under it execute (an army group's front is split by
            // the game into several roots; each is named)
            if let Ok(plan) = ui::read(process, |r, i| {
                armies::orders::of_named(r, i, army, &Default::default())
            }) {
                detail["roots"] = json!(armies::roots_executing(&Value::from(plan)));
            }
            if !retry {
                plan_judge::note(
                    json!({"kind": plan_judge::KIND, "tool": "army_plan_execute", "army": army,
                    "run": run}),
                );
            }
            Ok(if now == run && unexecuted.is_empty() {
                journal::Outcome::Reached(detail)
            } else if retry {
                journal::Outcome::Unknown
            } else {
                journal::Outcome::Unchanged(detail)
            })
        };
        let mut settle = || settle_read().map(|o| settle::after_post(ip_posted.get(), o));
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            if let Some(ch) = exec_route.as_mut() {
                let reply = execute_in_process(process, ch, army, run)?;
                ip_posted.set(Some(std::time::Instant::now()));
                *module_reply.borrow_mut() = reply;
                return Ok(());
            }
            match armies::execute(process, keys, army, run) {
                // S1936 ('war execute Legion Condor -> state 790: false
                // gui_target_unavailable: Army card not shown' seven times; the abroad read
                // said home): a card the bar does not show is executed by command when the
                // in-process orders family is usable
                Err(e) if card_not_shown(&e) => match inproc::route("orders") {
                    Some(mut ch) => {
                        let reply = execute_in_process(process, &mut ch, army, run)?;
                        ip_posted.set(Some(std::time::Instant::now()));
                        *module_reply.borrow_mut() = reply;
                        Ok(())
                    }
                    None => Err(e),
                },
                other => other,
            }
        };
        let receipt = actions.execute(id, &epoch, action, &mut settle, &mut dispatch)?;
        let mut out = match mode_receipt {
            Some(mode) => json!({"receipt":receipt,"mode_receipt":mode}),
            None => json!({"receipt":receipt}),
        };
        let reply = module_reply.borrow().clone();
        if !reply.is_null() {
            out["in_process"] = reply;
        }
        Ok(out)
    }
}

impl MacClock {
    /// `hoi4_army_assign` through `Control` or the module lane (order_lane.rs): on the lane every input step refuses
    /// (`order_lane::needs_input`) before anything is sent, so the order goes through `Control` instead.
    fn order_army_assign(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        let preflight = || {
            if lane {
                Err(order_lane::needs_input())
            } else {
                self.keys.preflight()
            }
        };
        let _ = name;
        allowed(args, &["state_id", "army", "request_id", "lease_token"])?;
        let state = args
            .get("state_id")
            .and_then(Value::as_i64)
            .filter(|v| (1..4096).contains(v))
            .ok_or_else(|| Error::new("invalid_arguments", "state_id must be 1..4095"))?
            as i32;
        let target = args.get("army").and_then(Value::as_str);
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let epoch = guard.observe(process)?.epoch;
        authority.authorize(token, &epoch)?;
        let action = json!({"kind":"army_assign","state_id":state,"army":target});
        let keys = &self.keys;
        if actions.receipt_exists(id) {
            // A retry settles from the baseline stored in the intent; the pre-checks
            // would refuse now that the divisions have moved.
            let mut settle = |baseline: &Value| {
                let now = armies::armies(process)?;
                let now_roster = settle::Roster::from_view(&now);
                let (before_roster, pool) = settle::Roster::from_baseline(baseline);
                Ok(
                    match (baseline["army"].as_str(), baseline["take"].as_u64()) {
                        (Some(army), Some(take)) => settle::army_assign(
                            &before_roster,
                            &now_roster,
                            army,
                            &pool,
                            take as usize,
                        )
                        .outcome(now),
                        _ => journal::Outcome::Diverged(now),
                    },
                )
            };
            let receipt = actions.execute_baselined(
                id,
                &epoch,
                action,
                Value::Null,
                &mut settle,
                &mut || Err(Error::new("action_uncertain", "A retry never dispatches")),
            )?;
            return Ok(json!({"receipt":receipt}));
        }
        let before = armies::armies(process)?;
        let before_roster = settle::Roster::from_view(&before);
        // a named army elsewhere is reached by command only (the in-process transfer)
        let plan = match target {
            Some(army) if inproc::route("units").is_some() => {
                armies::plan_assign_remote(&before, state, army, armies::ARMY_CAP)?
            }
            _ => armies::plan_assign(&before, state, target, armies::ARMY_CAP)?,
        };
        armies::assign_preflight(&plan)?;
        armies::check_create(&before, state, false)?;
        // by command when the module serves units: the unassigned divisions of the state go into the army
        // (units.transfer, the army card's Assign) or form a new army (units.new_army), no window
        let mut units_route = inproc::route("units");
        let had_route = units_route.is_some();
        if !had_route {
            preflight()?;
        }
        let pool = armies::unassigned_ids(&before, state);
        let mut baseline = before_roster.baseline(&pool);
        if let armies::AssignMode::Absorb { army } = &plan.mode {
            baseline["army"] = json!(army);
            baseline["take"] = json!(plan.take);
        }
        let mut settle = |_: &Value| {
            let now = armies::armies(process)?;
            let now_roster = settle::Roster::from_view(&now);
            Ok(if let armies::AssignMode::Absorb { army } = &plan.mode {
                settle::army_assign(&before_roster, &now_roster, army, &pool, plan.take)
                    .outcome(now)
            } else {
                // a new army of this order's own pool: another order's new army is not this one's
                settle::army_create_own(&before_roster, &now_roster, &pool).outcome(now)
            })
        };
        let mut units_reply = None;
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            units_reply = module_in_process(&mut units_route, |ch| {
                let take: Vec<String> = pool.iter().take(plan.take).cloned().collect();
                let divs = ui::read(process, |r, i| armies::division_ptrs(r, i, &take))?;
                Ok(match &plan.mode {
                    armies::AssignMode::Absorb { army } => {
                        let g = ui::read(process, |r, i| armies::group_address(r, i, army))?;
                        inproc_units::transfer(ch, g, &divs)
                    }
                    armies::AssignMode::CreateNew => inproc_units::new_army(ch, &divs),
                })
            })?;
            if units_reply.is_some() {
                return Ok(());
            }
            if had_route {
                preflight()?;
            }
            armies::assign(process, keys, &plan)
        };
        let receipt =
            actions.execute_baselined(id, &epoch, action, baseline, &mut settle, &mut dispatch)?;
        Ok(with_inproc(receipt, units_reply))
    }
}

impl MacClock {
    /// `hoi4_army_create` through `Control` or the module lane (order_lane.rs): on the lane an input step refuses
    /// (`order_lane::needs_input`) before anything is sent; after the intent it answers module_declined.
    fn order_army_create(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        let _ = name;
        // on the lane an input step refuses before anything is sent (the order goes through `Control` instead)
        let preflight = || {
            if lane {
                Err(order_lane::needs_input())
            } else {
                self.keys.preflight()
            }
        };
        allowed(
            args,
            &["state_id", "absorb_existing", "request_id", "lease_token"],
        )?;
        let absorb = args
            .get("absorb_existing")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let state = args
            .get("state_id")
            .and_then(Value::as_i64)
            .filter(|v| (1..4096).contains(v))
            .ok_or_else(|| Error::new("invalid_arguments", "state_id must be 1..4095"))?
            as i32;
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let epoch = guard.observe(process)?.epoch;
        authority.authorize(token, &epoch)?;
        let action = json!({"kind":"army_create","state_id":state});
        if actions.receipt_exists(id) {
            // a retry (or a picture's look) settles from the intent's baseline: this order's own pool of
            // divisions and the army names before it, never a re-read taken after the order
            let mut settle =
                |baseline: &Value| {
                    let now = armies::armies(process)?;
                    let (before_roster, pool) = settle::Roster::from_baseline(baseline);
                    if pool.is_empty() {
                        return Ok(journal::Outcome::Unknown);
                    }
                    Ok(settle::army_create_own(
                        &before_roster,
                        &settle::Roster::from_view(&now),
                        &pool,
                    )
                    .outcome(now))
                };
            let receipt = actions.execute_baselined(
                id,
                &epoch,
                action,
                Value::Null,
                &mut settle,
                &mut || Err(Error::new("action_uncertain", "A retry never dispatches")),
            )?;
            return Ok(json!({"receipt":receipt}));
        }
        let before = armies::armies(process)?;
        let before_roster = settle::Roster::from_view(&before);
        // by command when the module serves units: a new army of the state's unassigned divisions
        // (units.new_army); absorb_existing (the box over every division there) keeps the mouse path
        let mut units_route = if absorb { None } else { inproc::route("units") };
        let had_route = units_route.is_some();
        armies::check_create(&before, state, absorb)?;
        if !had_route {
            preflight()?;
        }
        let pool = armies::unassigned_ids(&before, state);
        let baseline = before_roster.baseline(&pool);
        let keys = &self.keys;
        let mut settle = |_: &Value| {
            let now = armies::armies(process)?;
            plan_judge::note(
                json!({"kind": plan_judge::KIND, "tool": "army_create", "roster": before_roster}),
            );
            // Identity only (movement, strength and plans drift at speed), and only this order's own divisions:
            // another order's new army in the same hours is not this one's
            let now_roster = settle::Roster::from_view(&now);
            Ok(if pool.is_empty() {
                settle::army_create(&before_roster, &now_roster)
            } else {
                settle::army_create_own(&before_roster, &now_roster, &pool)
            }
            .outcome(now))
        };
        let mut units_reply = None;
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            if !pool.is_empty() {
                units_reply = module_in_process(&mut units_route, |ch| {
                    let divs = ui::read(process, |r, i| armies::division_ptrs(r, i, &pool))?;
                    Ok(inproc_units::new_army(ch, &divs))
                })?;
                if units_reply.is_some() {
                    return Ok(());
                }
            }
            if had_route {
                preflight()?;
            }
            armies::create(process, keys, state, absorb)
        };
        let receipt =
            actions.execute_baselined(id, &epoch, action, baseline, &mut settle, &mut dispatch)?;
        Ok(with_inproc(receipt, units_reply))
    }

    /// `hoi4_train` through `Control` or the module lane (order_lane.rs), as `order_army_create`.
    fn order_train(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        let _ = name;
        // on the lane an input step refuses before anything is sent (the order goes through `Control` instead)
        let preflight = || {
            if lane {
                Err(order_lane::needs_input())
            } else {
                self.keys.preflight()
            }
        };
        allowed(
            args,
            &[
                "template",
                "count",
                "deploy_state_id",
                "request_id",
                "lease_token",
            ],
        )?;
        let deploy_state = args
            .get("deploy_state_id")
            .and_then(Value::as_i64)
            .filter(|v| (1..4096).contains(v))
            .ok_or_else(|| Error::new("invalid_arguments", "deploy_state_id must be 1..4095"))?
            as i32;
        let template = string(args, "template")?;
        if template.is_empty() || template.len() > 128 || template.chars().any(char::is_control) {
            return Err(Error::new("invalid_arguments", "Invalid template name"));
        }
        let count = args
            .get("count")
            .and_then(Value::as_u64)
            .filter(|v| (1..=24).contains(v))
            .ok_or_else(|| Error::new("invalid_arguments", "count must be 1..24"))?
            as usize;
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let epoch = guard.observe(process)?.epoch;
        authority.authorize(token, &epoch)?;
        let queued = || -> Result<usize> {
            process.begin_snapshot()?;
            let r = crate::memory::Reader::new(process);
            let n = deployment::queued(&r, process.image_base(), template)?;
            process.check()?;
            Ok(n)
        };
        // The queues standing before: the verdict counts the lines of the queues added since,
        // not the template's total, which falls whenever an older queue deploys meanwhile.
        let standing = {
            process.begin_snapshot()?;
            let r = crate::memory::Reader::new(process);
            let ids = deployment::queue_ids(&r, process.image_base(), template)?;
            process.check()?;
            ids
        };
        let retry = actions.receipt_exists(id);
        // in process (family `training`): the Train button's command, then the new queue's series,
        // lines and location, no panel; the deploy state's first own province as the location click
        let mut train_route = if retry {
            None
        } else {
            inproc::route("training")
        };
        let train_province = match train_route {
            Some(_) => mapdata::game_dir(&epoch.game.exe)
                .and_then(|d| mapdata::state_provinces(&d, deploy_state))
                .ok()
                .and_then(|p| p.first().copied()),
            None => None,
        };
        if train_province.is_none() {
            train_route = None;
        }
        if !retry && train_route.is_none() {
            preflight()?;
        }
        let action = json!({"kind":"train","template":template,"count":count});
        let keys = &self.keys;
        // the lines the game itself refused (its own check: a template cap, manpower), as the
        // in-process filling reports them: the lines it took are the order done, not a divergence
        // (live 129, s129a/g129a: a capped queue read action_diverged and was asked again)
        let game_short: std::cell::Cell<Option<(i64, String)>> = std::cell::Cell::new(None);
        // the in-process route's own read-back (the queue's lines before and after, read until they
        // stand still): the lines the posts added. The verdict closes on it at once; without it a
        // batch left the receipt Posted and a later look, its baseline read after the post, saw 0
        let inproc_added: std::cell::Cell<Option<(i64, i64)>> = std::cell::Cell::new(None);
        let mut settle = || {
            let now = queued()?;
            if let Some((before, after)) = inproc_added.get() {
                let short = game_short.take();
                game_short.set(short.clone());
                return Ok(inproc_train_outcome(
                    template, now, before, after, count, short,
                ));
            }
            process.begin_snapshot()?;
            let r = crate::memory::Reader::new(process);
            let added = deployment::added_lines(&r, process.image_base(), template, &standing)?;
            process.check()?;
            let mut detail = json!({"template":template,"queued_lines":now,"added_lines":added});
            let short = game_short.take();
            game_short.set(short.clone());
            Ok(if retry {
                journal::Outcome::Diverged(detail)
            } else if let Some((n, why)) =
                short.filter(|(n, _)| added > 0 && added as i64 + n == count as i64)
            {
                detail["short"] = json!(n);
                detail["short_reason"] = json!(why);
                journal::Outcome::Reached(detail)
            } else {
                settle::lines_added_exactly(added as i64, count as i64).outcome(detail)
            })
        };
        let mut train_reply = None;
        let in_process = train_route.is_some();
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            if let Some(p) = train_province {
                train_reply =
                    inproc_training::train(process, &mut train_route, template, count, p)?;
                if let Some(reply) = &train_reply {
                    if let (Some(after), Some(before)) =
                        (reply["lines"].as_i64(), reply["lines_before"].as_i64())
                    {
                        inproc_added.set(Some((before, after)));
                    }
                    if let Some(n) = reply["short"].as_i64().filter(|n| *n > 0) {
                        let why = reply["short_reason"].as_str().unwrap_or("").to_string();
                        game_short.set(Some((n, why)));
                    }
                }
                if train_reply.is_some() {
                    return Ok(());
                }
                preflight()?;
            }
            deployment::train(process, keys, template, count)?;
            deployment::set_locations(process, keys, deploy_state).map(|_| ())
        };
        // the in-process route reads its own effect back before it answers: its outcome is final
        // in a batch too (a deferred verdict would wait for a look that cannot rebuild the baseline)
        let mode = match (in_process, crate::image::verdict_mode()) {
            (true, crate::image::VerdictMode::Defer | crate::image::VerdictMode::Early) => {
                crate::image::VerdictMode::Judge
            }
            (_, m) => m,
        };
        let receipt = crate::image::with_verdict_mode(mode, || {
            actions.execute(id, &epoch, action, &mut settle, &mut dispatch)
        })?;
        Ok(with_inproc(receipt, train_reply))
    }

    /// The air orders (mission, rebase, wing structure) through `Control`; a mission or rebase also through the module
    /// lane (order_lane.rs), where the mouse fallback refuses before anything is sent or answers module_declined.
    fn order_air(
        &self,
        process: &(dyn Process + Send + Sync),
        name: &str,
        args: &serde_json::Map<String, Value>,
        ctl: order_lane::Ctl<'_>,
    ) -> Result<Value> {
        let order_lane::Ctl {
            guard,
            authority,
            actions,
            lane,
        } = ctl;
        enum Air {
            Mission {
                // one wing, or several ordered in one input sequence (air::assign_many)
                wings: Vec<String>,
                mission: String,
                state: i32,
                region: Option<i32>,
                mask: i32,
            },
            Rebase {
                // one wing, or several to the same base in one call (airact::rebase_many)
                wings: Vec<String>,
                state: i32,
            },
            Create {
                state: i32,
                aircraft: String,
            },
            Disband {
                wing: String,
            },
            Hold {
                wing: String,
            },
            Split {
                wing: String,
            },
            Merge {
                wing: String,
                with: Option<String>,
            },
        }
        // The bulk path (a base click selects every wing at the base; airact::missions_by_base,
        // airact::rebase_by_base), the single path its fallback in the same call.
        let bulk = args.get("bulk").and_then(Value::as_bool).unwrap_or(false);
        let no_mouse = args
            .get("no_mouse")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let op = match name {
            "hoi4_air_mission" => {
                allowed(
                    args,
                    &[
                        "wing",
                        "wings",
                        "mission",
                        "state_id",
                        "region",
                        "bulk",
                        "no_mouse",
                        "request_id",
                        "lease_token",
                    ],
                )?;
                let wings: Vec<String> = match args.get("wings") {
                    Some(list) => {
                        let list = list
                            .as_array()
                            .filter(|l| (1..=24).contains(&l.len()))
                            .ok_or_else(|| {
                                Error::new("invalid_arguments", "wings must list 1..24 wing names")
                            })?;
                        let mut out: Vec<String> = Vec::new();
                        for v in list {
                            let w = v
                                .as_str()
                                .filter(|w| !w.is_empty() && w.len() <= 128)
                                .ok_or_else(|| {
                                    Error::new(
                                        "invalid_arguments",
                                        "a wing name must be 1..128 characters",
                                    )
                                })?;
                            if !out.iter().any(|o| o == w) {
                                out.push(w.to_string());
                            }
                        }
                        if args.get("wing").is_some() {
                            return Err(Error::new(
                                "invalid_arguments",
                                "give wing or wings, not both",
                            ));
                        }
                        out
                    }
                    None => vec![airact::text_arg(args, "wing", 128)?],
                };
                let mission = airact::text_arg(args, "mission", 40)?;
                let Some(&(_, frame)) = air::MISSIONS.iter().find(|(n, _)| *n == mission) else {
                    return Err(Error::new(
                        "invalid_arguments",
                        format!(
                            "mission must be one of {}",
                            air::MISSIONS
                                .iter()
                                .map(|m| m.0)
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    ));
                };
                // training has no region: without state_id or region the first wing's own base
                // state stands in (live 129, s129c T1: a training order asked for a state it never
                // uses)
                let (state, region) = if mission == "training"
                    && args.get("state_id").is_none()
                    && args.get("region").is_none()
                {
                    let (_, own_wings) = airact::own_ext(process, true, None)?;
                    let base = own_wings
                        .iter()
                        .find(|w| w.name == wings[0])
                        .and_then(|w| w.base_state)
                        .filter(|s| *s > 0)
                        .ok_or_else(|| {
                            Error::new(
                                "wing_unknown",
                                format!("no own wing {} with a base state", wings[0]),
                            )
                        })?;
                    (base, None)
                } else {
                    airact::resolve_region(
                        process,
                        args.get("state_id")
                            .map(|_| airact::state_arg(args, "state_id"))
                            .transpose()?,
                        args.get("region")
                            .map(|_| airact::region_arg(args))
                            .transpose()?,
                    )?
                };
                Air::Mission {
                    wings,
                    // training has no region in memory (air::assign)
                    region: if mission == "training" { None } else { region },
                    mission,
                    state,
                    mask: 1 << (frame - 1),
                }
            }
            "hoi4_air_rebase" => {
                allowed(
                    args,
                    &[
                        "wing",
                        "wings",
                        "state_id",
                        "host",
                        "bulk",
                        "no_mouse",
                        "request_id",
                        "lease_token",
                    ],
                )?;
                let wings = match args.get("wings") {
                    Some(list) => {
                        if args.get("wing").is_some() {
                            return Err(Error::new(
                                "invalid_arguments",
                                "give wing or wings, not both",
                            ));
                        }
                        let list = list
                            .as_array()
                            .filter(|l| (1..=24).contains(&l.len()))
                            .ok_or_else(|| {
                                Error::new("invalid_arguments", "wings must list 1..24 wing names")
                            })?;
                        let mut out: Vec<String> = Vec::new();
                        for v in list {
                            let w = v
                                .as_str()
                                .filter(|w| !w.is_empty() && w.len() <= 128)
                                .ok_or_else(|| {
                                    Error::new(
                                        "invalid_arguments",
                                        "a wing name must be 1..128 characters",
                                    )
                                })?;
                            if !out.iter().any(|o| o == w) {
                                out.push(w.to_string());
                            }
                        }
                        out
                    }
                    None => vec![airact::text_arg(args, "wing", 128)?],
                };
                Air::Rebase {
                    wings,
                    state: airact::state_arg(args, "state_id")?,
                }
            }
            "hoi4_air_wing_create" => {
                allowed(args, &["state_id", "aircraft", "request_id", "lease_token"])?;
                Air::Create {
                    state: airact::state_arg(args, "state_id")?,
                    aircraft: airact::text_arg(args, "aircraft", 96)?,
                }
            }
            "hoi4_air_wing_disband" => {
                allowed(args, &["wing", "request_id", "lease_token"])?;
                Air::Disband {
                    wing: airact::text_arg(args, "wing", 128)?,
                }
            }
            "hoi4_air_wing_split" => {
                allowed(args, &["wing", "request_id", "lease_token"])?;
                Air::Split {
                    wing: airact::text_arg(args, "wing", 128)?,
                }
            }
            "hoi4_air_wing_merge" => {
                allowed(args, &["wing", "with", "request_id", "lease_token"])?;
                Air::Merge {
                    wing: airact::text_arg(args, "wing", 128)?,
                    with: args
                        .get("with")
                        .map(|_| airact::text_arg(args, "with", 128))
                        .transpose()?,
                }
            }
            _ => {
                allowed(args, &["wing", "no_mouse", "request_id", "lease_token"])?;
                Air::Hold {
                    wing: airact::text_arg(args, "wing", 128)?,
                }
            }
        };
        let id = string(args, "request_id")?;
        let token = string(args, "lease_token")?;
        let expected = guard.observe_context(process)?;
        let epoch = guard.epoch();
        let lease_end = authority.authorize(token, &epoch)?;
        let fence = action_fence::Fence {
            process,
            epoch: &epoch,
            expected: &expected,
            authority,
            token,
            until: (Instant::now() + Duration::from_secs(120)).min(lease_end),
            stop: None,
        };
        let check_input = || fence.input_check();
        let bounded_keys = self.keys.guarded(&fence, &check_input)?;
        let process: &dyn Process = &fence;
        let keys = &bounded_keys;
        // on the lane the mouse path refuses before anything is sent (the order goes through `Control` instead);
        // past the intent the lane answers module_declined: never a silent mouse run beside an input order
        let preflight = || {
            if lane {
                Err(order_lane::needs_input())
            } else {
                bounded_keys.preflight()
            }
        };
        let retry = actions.receipt_exists(id);
        // a rebase to the country we volunteer for (`host`), and a wing stationed
        // abroad (a volunteer) named in an order, read the other countries' air bases too
        let host: Option<String> = match args.get("host") {
            None => None,
            Some(v) => Some(
                v.as_str()
                    .filter(|t| volunteers::valid_tag(t))
                    .ok_or_else(|| {
                        Error::new(
                            "invalid_arguments",
                            "host must be a country tag or ?<index>",
                        )
                    })?
                    .to_string(),
            ),
        };
        let named: Vec<String> = match &op {
            Air::Mission { wings, .. } | Air::Rebase { wings, .. } => wings.clone(),
            Air::Disband { wing } | Air::Hold { wing } | Air::Split { wing } => {
                vec![wing.clone()]
            }
            Air::Merge { wing, .. } => vec![wing.clone()],
            Air::Create { .. } => Vec::new(),
        };
        let (bases, wings) = airact::own(process)?;
        let abroad = named.iter().any(|n| {
            !wings
                .iter()
                .any(|w| w.name.trim().eq_ignore_ascii_case(n.trim()))
        });
        let (bases, wings) = if abroad || host.is_some() {
            airact::own_ext(process, abroad, host.as_deref())?
        } else {
            (bases, wings)
        };
        let own_now = || airact::own_ext(process, abroad, host.as_deref());
        // Pure refusals first; the plan of an already journaled request is never rebuilt.
        let mut rebase_plan = None;
        let mut create_plan = None;
        let mut split_plan = None;
        let mut merge_plan = None;
        let mut rebase_plans: Vec<airact::RebasePlan> = Vec::new();
        let mut before: Option<airact::WingSnap> = None;
        let mut befores: Vec<airact::WingSnap> = Vec::new();
        // live F40 (w20b1): which wings reach the mission's region from their bases; refused before input when none
        let mut mission_reach = Value::Null;
        if let Air::Mission {
            wings: names,
            region: Some(region),
            ..
        } = &op
        {
            mission_reach = air_mission_reach(process, &bases, &wings, names, *region);
            if !retry
                && mission_reach["in_range"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
                && mission_reach["range_unknown"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
                && mission_reach["within_bonus_bound"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
            {
                return Err(out_of_range_error(*region, mission_reach));
            }
        }
        if !retry {
            match &op {
                Air::Mission { wings: names, .. } => {
                    for wing in names {
                        befores.push(airact::plan_disband(&wings, wing)?);
                    }
                    before = befores.first().cloned();
                }
                Air::Rebase {
                    wings: names,
                    state,
                } => {
                    for wing in names {
                        rebase_plans.push(airact::plan_rebase(&bases, &wings, wing, *state)?);
                    }
                    rebase_plan = rebase_plans.first().cloned();
                }
                Air::Create { state, aircraft } => {
                    create_plan = Some(airact::plan_create(&bases, &wings, *state, aircraft)?);
                }
                Air::Disband { wing } => before = Some(airact::plan_disband(&wings, wing)?),
                Air::Hold { wing } => before = Some(airact::plan_hold(&wings, wing)?),
                Air::Split { wing } => split_plan = Some(airact::plan_split(&wings, wing)?),
                Air::Merge { wing, with } => {
                    merge_plan = Some(airact::plan_merge(&wings, wing, with.as_deref())?)
                }
            }
        }
        // The in-process backend (HOI4_BACKEND) for missions and rebases: the UI's own commands, no input.
        let mut air_route = match &op {
            Air::Mission { .. } | Air::Rebase { .. } if !retry => inproc::route("air"),
            // a training wing's hold is its training bit switched off: the air family's mission
            // command (live-passed), not the airwing family's region clear
            Air::Hold { .. }
                if !retry
                    && before
                        .as_ref()
                        .is_some_and(|b| airact::training_only(b.region_id, b.mission_mask)) =>
            {
                inproc::route("air")
            }
            // wing structure: the airwing family, OFF under auto until its live session passes
            Air::Hold { .. } | Air::Split { .. } | Air::Merge { .. } | Air::Disband { .. }
                if !retry =>
            {
                inproc::route("airwing")
            }
            _ => None,
        };
        if !retry && air_route.is_none() {
            preflight()?;
        }
        let action = match &op {
            Air::Mission {
                wings,
                mission,
                state,
                region,
                ..
            } => match wings.as_slice() {
                [wing] => {
                    json!({"kind":"air_mission","wing":wing,"mission":mission,"state_id":state,"region":region})
                }
                _ => {
                    json!({"kind":"air_mission","wings":wings,"mission":mission,"state_id":state,"region":region})
                }
            },
            Air::Rebase { wings, state } => match wings.as_slice() {
                [wing] => json!({"kind":"air_rebase","wing":wing,"state_id":state}),
                _ => json!({"kind":"air_rebase","wings":wings,"state_id":state}),
            },
            Air::Create { state, aircraft } => {
                json!({"kind":"air_wing_create","state_id":state,"aircraft":aircraft})
            }
            Air::Disband { wing } => json!({"kind":"air_wing_disband","wing":wing}),
            Air::Hold { wing } => json!({"kind":"air_hold","wing":wing}),
            Air::Split { wing } => json!({"kind":"air_wing_split","wing":wing}),
            Air::Merge { wing, with } => {
                json!({"kind":"air_wing_merge","wing":wing,"with":with})
            }
        };
        let info = std::cell::RefCell::new(Value::Null);
        let mut settle = || {
            let (bases_now, wings_now) = own_now()?;
            let snap_of = |n: &str| wings_now.iter().find(|w| w.name == n).map(airact::snap);
            Ok(match &op {
                Air::Mission { wings, mask, region, .. } if wings.len() > 1 => {
                    // several wings: all on it = Reached, some = Diverged (each named), none
                    // = Unchanged; the dispatch already waited for each wing's answer
                    let on = |n: &airact::WingSnap| n.mission_mask & mask == *mask && region.is_none_or(|r| n.region_id == r);
                    let rows: Vec<(String, Option<airact::WingSnap>)> =
                        wings.iter().map(|w| (w.clone(), snap_of(w))).collect();
                    let reached = rows.iter().filter(|(_, n)| n.as_ref().is_some_and(on)).count();
                    let detail = json!({"changed": reached,
                        "unchanged": rows.iter().filter(|(_, n)| !n.as_ref().is_some_and(on)).map(|(w, _)| w).collect::<Vec<_>>(),
                        "wings": rows.iter().map(|(w, n)| {
                            let mut row = json!({"wing": w,
                                "flying": n.as_ref().is_some_and(on),
                                "mission_mask": n.as_ref().map(|n| n.mission_mask),
                                "region_id": n.as_ref().map(|n| n.region_id)});
                            // F90: every wing left off the mission carries why (the game's refusal, the reach)
                            if !n.as_ref().is_some_and(on) {
                                row["reason"] = air_wing_reason(w, n.as_ref(), *mask, *region, &info.borrow(), &mission_reach);
                            }
                            row
                        }).collect::<Vec<_>>()});
                    if reached == rows.len() {
                        journal::Outcome::Reached(detail)
                    } else if reached > 0 {
                        journal::Outcome::Diverged(detail)
                    } else {
                        journal::Outcome::Unchanged(detail)
                    }
                }
                Air::Mission { wings, mask, region, .. } => {
                    let wing = &wings[0];
                    let now = snap_of(wing);
                    let verdict = match (&before, retry) {
                        (Some(b), false) => airact::settle_mission(b, now.as_ref(), *mask, *region),
                        _ => match &now {
                            Some(n) if n.mission_mask & mask == *mask && region.is_none_or(|r| n.region_id == r) => settle::Verdict::Reached,
                            Some(_) => settle::Verdict::Unchanged,
                            None => settle::Verdict::Unknown,
                        },
                    };
                    verdict.outcome(json!({"wing":now.map(|n| json!({"mission_mask":n.mission_mask,"region_id":n.region_id}))}))
                }
                Air::Rebase { wings, state } if wings.len() > 1 => {
                    let to = bases_now.iter().find(|b| b.state == Some(*state)).map(|b| b.id).unwrap_or(-1);
                    let rows: Vec<(String, Option<airact::WingSnap>)> =
                        wings.iter().map(|w| (w.clone(), snap_of(w))).collect();
                    let moving = |n: &airact::WingSnap| n.base_id == to || n.transfer_base_id == to;
                    let reached = rows.iter().filter(|(_, n)| n.as_ref().is_some_and(moving)).count();
                    let detail = json!({"changed": reached,
                        "unchanged": rows.iter().filter(|(_, n)| !n.as_ref().is_some_and(moving)).map(|(w, _)| w).collect::<Vec<_>>(),
                        "wings": rows.iter().map(|(w, n)| json!({"wing": w,
                        "moving": n.as_ref().is_some_and(moving),
                        "base_id": n.as_ref().map(|n| n.base_id),
                        "transfer_to_base_id": n.as_ref().map(|n| n.transfer_base_id)})).collect::<Vec<_>>()});
                    if reached == rows.len() {
                        journal::Outcome::Reached(detail)
                    } else if reached > 0 {
                        journal::Outcome::Diverged(detail)
                    } else {
                        journal::Outcome::Unchanged(detail)
                    }
                }
                Air::Rebase { wings, state } => {
                    let wing = &wings[0];
                    let now = snap_of(wing);
                    let to = bases_now.iter().find(|b| b.state == Some(*state)).map(|b| b.id).unwrap_or(-1);
                    let verdict = match (&rebase_plan, retry) {
                        (Some(p), false) => airact::settle_rebase(&p.before, now.as_ref(), p.to_base_id),
                        _ => match &now {
                            Some(n) if n.base_id == to || n.transfer_base_id == to => settle::Verdict::Reached,
                            Some(_) => settle::Verdict::Unchanged,
                            None => settle::Verdict::Unknown,
                        },
                    };
                    verdict.outcome(json!({"wing":now.map(|n| json!({"base_id":n.base_id,"transfer_to_base_id":n.transfer_base_id}))}))
                }
                Air::Create { .. } => match &create_plan {
                    Some(p) => {
                        let (verdict, added) = airact::settle_create(p, &wings_now);
                        verdict.outcome(json!({"new_wings":added}))
                    }
                    None => journal::Outcome::Unknown,
                },
                Air::Disband { wing } => match &before {
                    Some(b) => airact::settle_disband(b, &wings_now).outcome(json!({"wing_present":snap_of(wing).is_some()})),
                    None => {
                        if snap_of(wing).is_none() { journal::Outcome::Reached(json!({"wing_present":false})) } else { journal::Outcome::Unchanged(json!({"wing_present":true})) }
                    }
                },
                Air::Split { .. } => match &split_plan {
                    Some(p) => {
                        let (verdict, added) = airact::settle_split(p, &wings_now);
                        verdict.outcome(json!({"new_wings":added}))
                    }
                    None => journal::Outcome::Unknown,
                },
                Air::Merge { wing, .. } => match &merge_plan {
                    Some(p) => airact::settle_merge(p, &wings_now)
                        .outcome(json!({"wing_present":snap_of(wing).is_some(),"group_left":p.group.iter().filter(|n| snap_of(n).is_some()).count()})),
                    None => journal::Outcome::Unknown,
                },
                Air::Hold { wing } => {
                    let now = snap_of(wing);
                    let verdict = match (&before, retry) {
                        (Some(b), false) => airact::settle_hold(b, now.as_ref()),
                        _ => match &now {
                            Some(n) if n.region_id <= 0 => settle::Verdict::Reached,
                            Some(_) => settle::Verdict::Unchanged,
                            None => settle::Verdict::Unknown,
                        },
                    };
                    verdict.outcome(json!({"wing":now.map(|n| json!({"mission_mask":n.mission_mask,"region_id":n.region_id}))}))
                }
            })
        };
        let mut dispatch = || {
            authority.authorize(token, &epoch)?;
            if retry {
                return Err(Error::new(
                    "action_uncertain",
                    "A retried request is never dispatched again",
                ));
            }
            if let Some(ch) = air_route.as_mut() {
                let mut reread = || own_now().ok().map(|(_, w)| w);
                let done = match &op {
                    Air::Mission {
                        wings: names,
                        region,
                        mask,
                        ..
                    } => {
                        inproc::air_mission(ch, &bases, &wings, names, *region, *mask, &mut reread)
                    }
                    Air::Rebase { .. } => {
                        inproc::air_rebase(ch, &bases, &wings, &rebase_plans, &mut reread)
                    }
                    Air::Hold { wing } => inproc::air_hold(ch, &wings, wing, &mut reread),
                    Air::Disband { wing } => inproc::air_disband(ch, &wings, wing, &mut reread),
                    Air::Split { .. } => match split_plan.as_ref() {
                        Some(p) => inproc::air_split(ch, &wings, p, &mut reread),
                        None => inproc::Routed::Gui,
                    },
                    Air::Merge { .. } => match merge_plan.as_ref() {
                        Some(p) => inproc::air_merge(ch, &wings, p, &mut reread),
                        None => inproc::Routed::Gui,
                    },
                    _ => inproc::Routed::Gui,
                };
                match done {
                    inproc::Routed::Done(v) => {
                        *info.borrow_mut() = v;
                        return Ok(());
                    }
                    inproc::Routed::Refused(what) => return Err(inproc::refused_error(&what)),
                    inproc::Routed::Gui => {}
                }
                // w129a: 8 mouse fallbacks of 7.7-53.9 s inside war turns: an order the module
                // could take and handed back does not go to the mouse when the caller asks so (the executor in a
                // war turn); an order with no in-process path (a new wing) still takes the mouse
                if no_mouse && !matches!(op, Air::Create { .. }) {
                    return Err(inproc::mouse_declined("this air order"));
                }
                // refused or not run: the GUI path decides, in this same call
                preflight()?;
            }
            *info.borrow_mut() = match &op {
                Air::Mission {
                    wings,
                    mission,
                    state,
                    region,
                    ..
                } if wings.len() > 1 => {
                    let (outcomes, by_base) = if bulk {
                        airact::missions_by_base(process, keys, wings, mission, *state, *region)?
                    } else {
                        (
                            airact::missions(process, keys, wings, mission, *state, *region)?,
                            Vec::new(),
                        )
                    };
                    let failed: Vec<Value> = outcomes
                        .iter()
                        .filter_map(|(w, e)| {
                            e.as_ref()
                                .map(|e| json!({"wing": w, "code": e.code, "message": e.message}))
                        })
                        .collect();
                    if failed.len() == outcomes.len() {
                        if let Some((_, Some(e))) = outcomes.into_iter().next() {
                            return Err(e);
                        }
                    }
                    json!({"wings":wings,"mission":mission,"state_id":state,"failed":failed,"by_base":by_base})
                }
                Air::Mission {
                    wings,
                    mission,
                    state,
                    region,
                    ..
                } => {
                    let wing = &wings[0];
                    airact::mission(process, keys, wing, mission, *state, *region)?;
                    json!({"wing":wing,"mission":mission,"state_id":state})
                }
                Air::Rebase { wings, state } if wings.len() > 1 => {
                    let (outcomes, by_base) = if bulk {
                        airact::rebase_by_base(process, keys, &rebase_plans)?
                    } else {
                        (
                            airact::rebase_many(process, keys, &rebase_plans)?,
                            Vec::new(),
                        )
                    };
                    let failed: Vec<Value> = outcomes
                        .iter()
                        .filter_map(|(w, e)| {
                            e.as_ref()
                                .map(|e| json!({"wing": w, "code": e.code, "message": e.message}))
                        })
                        .collect();
                    if failed.len() == outcomes.len() {
                        if let Some((_, Some(e))) = outcomes.into_iter().next() {
                            return Err(e);
                        }
                    }
                    json!({"wings":wings,"to_state":state,"failed":failed,"by_base":by_base})
                }
                Air::Rebase { .. } => airact::rebase(
                    process,
                    keys,
                    rebase_plan
                        .as_ref()
                        .ok_or_else(|| Error::new("invalid_arguments", "No plan"))?,
                )?,
                Air::Create { .. } => airact::create_wing(
                    process,
                    keys,
                    create_plan
                        .as_ref()
                        .ok_or_else(|| Error::new("invalid_arguments", "No plan"))?,
                )?,
                Air::Disband { wing } => airact::disband(process, keys, wing)?,
                Air::Hold { wing } => airact::hold(process, keys, wing)?,
                Air::Split { .. } => airact::split(
                    process,
                    keys,
                    split_plan
                        .as_ref()
                        .ok_or_else(|| Error::new("invalid_arguments", "No plan"))?,
                )?,
                Air::Merge { .. } => airact::merge(
                    process,
                    keys,
                    merge_plan
                        .as_ref()
                        .ok_or_else(|| Error::new("invalid_arguments", "No plan"))?,
                )?,
            };
            Ok(())
        };
        let receipt = actions.execute_with(id, &epoch, action, &mut settle, &mut dispatch, true)?;
        let (_, after) = own_now()?;
        let after_rows: Vec<Value> = match &op {
            Air::Mission { wings: names, .. } | Air::Rebase { wings: names, .. } => after
                .iter()
                .filter(|w| names.contains(&w.name))
                .map(|w| json!({"wing":w.name,"aircraft":w.planes,"air_base_state":w.base_state,
                    "missions":if w.region_id > 0 { airread::missions_in(w.mission_mask) } else { Vec::new() },
                    "standing_by":w.region_id <= 0,"region_id":(w.region_id > 0).then_some(w.region_id),
                    "region":w.region_name}))
                .collect(),
            Air::Hold { wing } => after
                .iter()
                .filter(|w| w.name == *wing)
                .map(|w| json!({"wing":w.name,"aircraft":w.planes,"air_base_state":w.base_state,
                    "transfer_to_base_id":(w.transfer_base_id > 0).then_some(w.transfer_base_id),
                    "missions":if w.region_id > 0 { airread::missions_in(w.mission_mask) } else { Vec::new() },
                    "standing_by":w.region_id <= 0,"region_id":(w.region_id > 0).then_some(w.region_id),
                    "region":w.region_name}))
                .collect(),
            Air::Create { state, .. } => after
                .iter()
                .filter(|w| w.base_state == Some(*state))
                .map(|w| json!({"wing":w.name,"aircraft":w.planes,"aircraft_type":w.equipment,"variant":w.variant}))
                .collect(),
            Air::Disband { .. } => Vec::new(),
            Air::Split { wing } | Air::Merge { wing, .. } => {
                let base = after.iter().find(|w| w.name == *wing).map(|w| w.base_id);
                after
                    .iter()
                    .filter(|w| Some(w.base_id) == base)
                    .map(|w| json!({"wing":w.name,"aircraft":w.planes,"aircraft_type":w.equipment}))
                    .collect()
            }
        };
        let answer = air_answer(
            json!(receipt),
            json!(*info.borrow()),
            after_rows,
            mission_reach,
        );
        Ok(answer)
    }
}
