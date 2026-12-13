//! Continuous planning (seat 303, 6 Dec 2026; docs/dev/ROLLING_PLAN.md section 8): when the stage
//! the plan describes is finished, the next stage is written and merged while the game runs.
//!
//! Plan key `continuous` (nothing here runs unless `enabled` is true):
//!   {"enabled": true, "end_goal"?: "world_conquest", "retry_days"?: 30}
//!
//! The executor's part (reads only, never input, never a pause):
//! - judge: at the strategy cadence every `goals[]` row with a `done` predicate is judged. The
//!   stage is due when every such row holds (or the plan has none), when the plan `goal` is
//!   reached, or when the player asked with `hoi4_plan {op:request_revision}` (RUN/stage/ask.json).
//!   An unknown predicate waits; one request per finished stage.
//! - request: RUN/stage/request-<n>.json with the reason, the goal rows' truth, the sha256 of the
//!   plan in force, the end goal and three reads (hoi4_overview, hoi4_wars,
//!   hoi4_diplomacy_countries); feed `stage_due`.
//! - the writer (`python -m hoi4_live.planner.stage RUN --watch`, outside the runtime) answers
//!   with RUN/plan.stage.json {"seq", "base_sha256", "summary", "keys": {<plan key>: <whole new
//!   value>}} or with RUN/stage/refused-<n>.json {"why"}.
//! - apply: before the executor reads the plan, a candidate is applied when it answers the open
//!   request, its base is the plan in force, it touches no run setting and it adds at least one
//!   goal row with a `done` predicate that the plan in force does not have. The plan in force is
//!   kept as RUN/plans/plan.v<k>.json first; the merge holds the lock `hoi4_plan {op:set}` holds.
//!   Feed `plan_revised` and a wake_player row. A stale base writes RUN/stage/stale-<n>.json (the
//!   writer rebuilds on the new plan); any other refusal writes refused-<n>.json, feed
//!   `stage_refused`, and the trigger rests `retry_days` game days.
use super::GameHour;
use super::{item_id, judge, list, State, Tools, DAY, STRATEGY_EVERY};
use crate::plan_predicate::Truth;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const STAGE_DUE: &str = "stage_due";
pub const STAGE_REFUSED: &str = "stage_refused";
pub const PLAN_REVISED: &str = "plan_revised";
/// Keys a stage never writes: the run's own switches and the plan's bookkeeping.
const RUN_SETTINGS: [&str; 5] = ["active", "continuous", "stop_on_failure", "_meta", "speed"];
const DEFAULT_RETRY_DAYS: i64 = 30;
const DEFAULT_END_GOAL: &str = "world_conquest";

#[derive(Default)]
pub(super) struct Stage {
    /// the plan file the executor runs (set by the run loop)
    pub(super) path: Option<PathBuf>,
    /// last judgement of the goal rows (game hour)
    judged: Option<GameHour>,
    /// the open request (its number), None when every request is answered
    open: Option<u64>,
    /// the game hour the open request was written
    open_since: Option<GameHour>,
    /// after a refusal the trigger rests until then
    rest_until: Option<GameHour>,
    /// the goal rows the last request was for: one request per finished stage
    asked_for: Option<String>,
    /// the digest's `continuous` block
    pub(super) summary: Value,
    /// D10: the own states lost when the last emergency request went out (a request again only
    /// when more are lost), and the failing or aborted operations already asked for
    lost_asked: usize,
    ops_asked: Vec<String>,
}

/// D10: the share of the own states (lost and held) whose loss asks for a new stage: the plan's
/// `continuous.lost_share`, else computed from the country's size: more than one state lost.
pub(super) fn lost_share(plan: &Value, owned: usize) -> f64 {
    plan["continuous"]["lost_share"]
        .as_f64()
        .unwrap_or(1.0 / owned.max(1) as f64)
}

/// D10: the emergency triggers (c9 round 5): (reason, operations newly failing or aborted, own
/// states lost) when the loss of own states passes [`lost_share`] beyond the last request, or an
/// operation is failing past its first responder (a monitor `operation_failing` issue whose
/// obliged chain ran its first step) or was aborted by rule (plan_operation, D5).
fn emergency(state: &State, plan: &Value, wars: &Value) -> Option<(String, Vec<String>, Vec<i64>)> {
    let lost: Vec<i64> = list(wars, "occupied_own_states")
        .iter()
        .filter_map(|r| r["state_id"].as_i64())
        .collect();
    let held = wars["capital_land"]["states"]
        .as_array()
        .map_or(0, Vec::len);
    let owned = held + lost.len();
    let mut ops: Vec<String> = state
        .issues
        .open
        .iter()
        .filter(|i| {
            i["key"]
                .as_str()
                .is_some_and(|k| k.starts_with("operation_failing"))
                && i["id"]
                    .as_str()
                    .is_some_and(|id| state.oblige.steps_run(id) >= 1)
        })
        .filter_map(|i| i["key"].as_str().map(|k| k.to_string()))
        .collect();
    for k in state.done.keys().filter(|k| k.starts_with("opabort:")) {
        ops.push(format!("aborted:{}", &k["opabort:".len()..]));
    }
    ops.retain(|o| !state.stage.ops_asked.contains(o));
    ops.sort();
    let share = lost_share(plan, owned);
    let over = owned > 0
        && lost.len() > state.stage.lost_asked
        && lost.len() as f64 / owned as f64 > share;
    let reason = if over {
        format!(
            "own_states_lost: {} of {owned} own states held by the enemy (share {:.3} over {share:.3})",
            lost.len(),
            lost.len() as f64 / owned as f64
        )
    } else if !ops.is_empty() {
        format!("operations_failing: {}", ops.join(", "))
    } else {
        return None;
    };
    Some((reason, ops, lost))
}

/// D10: what failed, for the stage writer: the operations failing or aborted (with the
/// executor's note), the goal rows that do not hold, the own states lost and the measured
/// outcomes of the executor's obliged steps (round 4, D3).
fn failures(state: &State, plan: &Value, goals: &[Value], lost: &[i64]) -> Value {
    let mut ops = Vec::new();
    for (i, op) in list(plan, "operations").iter().enumerate() {
        let id = item_id(op).unwrap_or_else(|| format!("operations[{i}]"));
        let aborted = state.done.get(&format!("opabort:{id}")).copied();
        let raised = state.done.get(&format!("op:{id}:judge:raised")).copied();
        if aborted.is_none() && raised.is_none() {
            continue;
        }
        ops.push(json!({"id": id,
            "outcome": if aborted.is_some() { "aborted" } else { "failing" },
            "aborted_at": aborted, "failing_since": raised,
            "judge": state.op_notes.get(&format!("judge:{id}")),
            "note": state.op_notes.get(&id)}));
    }
    let mut measured: Vec<Value> = state.oblige.measured.values().cloned().collect();
    measured.sort_by_key(|r| r["hour"].as_i64().unwrap_or(0));
    json!({"operations": ops,
        "goals_not_done": goals.iter().filter(|g| g["holds"] != json!("true")).cloned().collect::<Vec<_>>(),
        "own_states_lost": lost, "measured": measured})
}

struct Config {
    end_goal: String,
    retry: GameHour,
    /// wall seconds the writer has to answer a request (`answer_minutes`)
    answer_secs: u64,
}

/// Wall minutes the stage writer has to answer (J2c, 10 Dec 2026: request-1 answered after 10.4
/// wall minutes, 30 game days at speed 2, after the leg had ended).
const DEFAULT_ANSWER_MINUTES: f64 = 5.0;
pub const STAGE_LATE: &str = "stage_late";

/// The plan's `continuous` block; None when continuous planning is off.
fn config(plan: &Value) -> Option<Config> {
    let c = &plan["continuous"];
    if c["enabled"] != json!(true) {
        return None;
    }
    Some(Config {
        end_goal: c["end_goal"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_END_GOAL)
            .to_string(),
        retry: c["retry_days"]
            .as_i64()
            .filter(|d| *d > 0)
            .unwrap_or(DEFAULT_RETRY_DAYS)
            * DAY,
        answer_secs: (c["answer_minutes"]
            .as_f64()
            .filter(|m| *m > 0.0)
            .unwrap_or(DEFAULT_ANSWER_MINUTES)
            * 60.0) as u64,
    })
}

fn stage_dir(plan_path: &Path) -> PathBuf {
    plan_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("stage")
}

/// The stage writer's heartbeat (RUN/stage/writer.json, rewritten every few seconds by
/// `python -m hoi4_live.planner.stage RUN --watch`, also while it waits on a model).
pub const WRITER_FILE: &str = "writer.json";
/// A heartbeat older than this (wall seconds) is a dead writer.
pub const WRITER_STALE_SECS: u64 = 120;
/// The state key of a re-planning readiness failure already told (cleared when it is ready).
const UNREADY_TOLD: &str = "replan:unready";
/// The state key of the wall second (unix) of this run's first readiness check.
const FIRST_CHECK: &str = "replan:first_wall";
/// Wall seconds after the first readiness check in which a writer with no heartbeat yet is
/// starting, not missing (J2f, 11 Dec 2026: the supervisor started the executor, then the writer
/// 0.03 s later; the check at game hour 0 found no writer.json and woke the player).
pub const WRITER_STARTUP_GRACE: i64 = 60;

/// Why re-planning cannot work in this run, if it cannot (pure but for the heartbeat's age): only
/// a campaign is judged (a test plan re-plans by hand); then continuous planning must be on, the
/// plan file known, and the stage writer's heartbeat fresh (live zwo1-3, 10 Dec 2026: 116 revise
/// duties each said "player woken (planning off)" and nothing named the cause once).
pub(super) fn unready(plan: &Value, plan_path: Option<&Path>) -> Option<String> {
    let (kind, _) = crate::session_mode::of_plan(Some(plan));
    if kind != crate::session_mode::Kind::Campaign {
        return None;
    }
    if config(plan).is_none() {
        return Some(
            "continuous planning is off in this campaign plan (continuous.enabled is not true): \
             the plan is never revised while the game runs"
                .into(),
        );
    }
    let Some(path) = plan_path else {
        return Some("no plan file: no stage can be requested".into());
    };
    let beat = stage_dir(path).join(WRITER_FILE);
    let age = std::fs::metadata(&beat)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
        .map(|d| d.as_secs());
    match age {
        Some(a) if a <= WRITER_STALE_SECS => None,
        Some(a) => Some(format!(
            "the stage writer is dead (its heartbeat {} is {a} s old): no stage request is \
             answered; restart python -m hoi4_live.planner.stage RUN --watch",
            beat.display()
        )),
        None => Some(format!(
            "the stage writer is not running (no heartbeat {}): no stage request is answered; \
             start python -m hoi4_live.planner.stage RUN --watch",
            beat.display()
        )),
    }
}

/// ONE loud readiness failure for re-planning: a wake and a feed row the first time [`unready`]
/// names a cause, none again while the same cause stands; ready again clears it. Returns the
/// cause.
pub(super) fn unready_told(
    state: &mut State,
    plan: &Value,
    plan_path: Option<&Path>,
    now: GameHour,
    starting: bool,
) -> Option<String> {
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let first = *state.done.entry(FIRST_CHECK.into()).or_insert(wall);
    let Some(why) = unready(plan, plan_path) else {
        // ready again after a told failure: said once, so the feed's row does not stand alone
        if state.done.remove(UNREADY_TOLD).is_some() {
            state.done.insert("replan:ready_again".into(), now);
            crate::watch::feed().note(
                "replanning_ready",
                false,
                json!({"why": "the stage writer's heartbeat is fresh: re-planning works again",
                    "game_hour": now}),
            );
        }
        return None;
    };
    // a writer with no heartbeat yet in the run's first minute is starting (the run loop's own
    // check; a revise duty that needs the writer now is told at once)
    if starting
        && why.starts_with("the stage writer is not running")
        && wall - first < WRITER_STARTUP_GRACE
    {
        return Some(why);
    }
    if !state.done.contains_key(UNREADY_TOLD) {
        state.done.insert(UNREADY_TOLD.into(), now);
        crate::watch::feed().note(
            "replanning_unready",
            true,
            json!({"why": why.clone(), "game_hour": now}),
        );
        wake(
            state,
            "stage",
            "replanning_unready".into(),
            format!(
                "RE-PLANNING IS NOT READY: {why}. Revise duties of this run are told here once."
            ),
            json!({"why": why.clone()}),
        );
    }
    Some(why)
}

/// Wall seconds since a file was last written (None: no file).
fn wall_age(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
        .map(|d| d.as_secs())
}

fn file(dir: &Path, kind: &str, n: u64) -> PathBuf {
    dir.join(format!("{kind}-{n}.json"))
}

/// The newest request number in RUN/stage (0: none yet).
fn newest(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    name.strip_prefix("request-")?
                        .strip_suffix(".json")?
                        .parse::<u64>()
                        .ok()
                })
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0)
}

fn answered(dir: &Path, n: u64) -> bool {
    file(dir, "applied", n).exists() || file(dir, "refused", n).exists()
}

fn write_json(path: &Path, value: &Value) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(
        &temporary,
        serde_json::to_vec_pretty(value).unwrap_or_default(),
    )?;
    std::fs::rename(&temporary, path)
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// When the next stage is due: the plan goal reached, every judgeable goal row holds, or no row
/// can be judged at all. An unknown or false row waits.
pub(super) fn due(rows: &[(String, Truth)], goal_reached: bool) -> Option<&'static str> {
    if goal_reached {
        return Some("goal_reached");
    }
    if rows.is_empty() {
        return Some("no_open_goals");
    }
    rows.iter()
        .all(|(_, t)| *t == Truth::True)
        .then_some("all_goals_done")
}

/// `hoi4_plan {op:request_revision}` with continuous planning on: the request is kept for the
/// executor (RUN/stage/ask.json), which writes it as a stage request with its reads. Ok(false):
/// continuous planning is off in this plan, nothing written.
pub fn ask(plan_path: &Path, reason: &str) -> crate::error::Result<bool> {
    let plan = super::read_plan(plan_path)?;
    if config(&plan).is_none() {
        return Ok(false);
    }
    write_json(
        &stage_dir(plan_path).join("ask.json"),
        &json!({"reason": reason, "by": "player"}),
    )?;
    Ok(true)
}

fn take_ask(dir: &Path) -> Option<String> {
    let path = dir.join("ask.json");
    let bytes = std::fs::read(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Some(v["reason"].as_str().unwrap_or("player request").to_string())
}

fn wake(state: &mut State, rule: &str, reason: String, message: String, evidence: Value) {
    state.gave_up.push(
        json!({"code": "wake_player", "rule": rule, "reason": reason,
        "message": message, "evidence": evidence}),
    );
}

/// The strategy-layer step (reads only): writer refusals noticed, goal rows judged, a request
/// written when the next stage is due.
pub(super) fn step(state: &mut State, tools: &dyn Tools, plan: &Value, now: GameHour) {
    let Some(cfg) = config(plan) else {
        state.stage.summary = Value::Null;
        return;
    };
    let Some(plan_path) = state.stage.path.clone() else {
        return;
    };
    let dir = stage_dir(&plan_path);
    // after a restart the open request is found again in the files
    if state.stage.open.is_none() && state.stage.judged.is_none() {
        let n = newest(&dir);
        if n > 0 && !answered(&dir, n) {
            state.stage.open = Some(n);
            state.stage.open_since = Some(now);
        }
    }
    if let Some(n) = state.stage.open {
        if file(&dir, "refused", n).exists() {
            let why = std::fs::read(file(&dir, "refused", n))
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .map(|v| v["why"].clone())
                .unwrap_or(Value::Null);
            crate::watch::feed().note(
                STAGE_REFUSED,
                true,
                json!({"seq": n, "why": why.clone(), "game_hour": now}),
            );
            wake(
                state,
                "stage",
                format!("stage_refused:{n}"),
                format!("The next stage (request {n}) was refused: {}. The plan in force keeps running; the request is made again in {} game days.", super::text_or(&why), cfg.retry / DAY),
                json!({"seq": n, "why": why}),
            );
            state.stage.open = None;
            state.stage.rest_until = Some(now + cfg.retry);
        } else if file(&dir, "applied", n).exists() {
            state.stage.open = None;
        } else if let Some(age) = wall_age(&file(&dir, "request", n))
            .filter(|a| *a > cfg.answer_secs)
            .filter(|_| !state.done.contains_key(&format!("stage:late:{n}")))
        {
            // THE ANSWER HAS A BOUND: past it the executor's own rules act (they never waited);
            // said once, and the late answer still goes in while its base is the plan in force
            state.done.insert(format!("stage:late:{n}"), now);
            crate::watch::feed().note(
                STAGE_LATE,
                true,
                json!({"seq": n, "wall_minutes": age / 60, "bound_minutes": cfg.answer_secs / 60,
                    "game_hour": now}),
            );
            wake(
                state,
                "stage",
                format!("stage_late:{n}"),
                format!("The next stage (request {n}) is unanswered after {} wall minutes (bound {}): the executor's own rules act meanwhile; the answer is applied when it comes only if the plan it was built on is still in force.", age / 60, cfg.answer_secs / 60),
                json!({"seq": n, "wall_seconds": age}),
            );
        } else if state
            .stage
            .open_since
            .is_some_and(|since| now >= since + cfg.retry)
        {
            // nobody answered in time: closed as refused, so the writer never applies it late
            let _ = write_json(
                &file(&dir, "refused", n),
                &json!({"why": "unanswered", "by": "executor", "game_hour": now}),
            );
        }
    }
    let asked = take_ask(&dir);
    let cadence = state
        .stage
        .judged
        .is_none_or(|at| now < at || now >= at + STRATEGY_EVERY);
    if asked.is_none() && !cadence {
        return;
    }
    state.stage.judged = Some(now);
    let mut rows: Vec<(String, Truth)> = Vec::new();
    for (i, g) in list(plan, "goals").iter().enumerate() {
        if g["done"].is_null() {
            continue;
        }
        let id = item_id(g).unwrap_or_else(|| format!("goals[{i}]"));
        let truth = judge(state, tools, &g["done"], now);
        rows.push((id, truth));
    }
    let goal_reached = state.strategy.goal.as_deref() == Some("reached");
    // D10: the emergency triggers read the war each judgement (one read)
    let wars = tools.call("hoi4_wars", &json!({})).unwrap_or(Value::Null);
    let urgent = emergency(state, plan, &wars);
    let reason = match &asked {
        Some(why) => Some(format!("player_request: {why}")),
        None => urgent
            .as_ref()
            .map(|(r, _, _)| r.clone())
            .or_else(|| due(&rows, goal_reached).map(str::to_string)),
    };
    let shown: Vec<Value> = rows
        .iter()
        .map(|(id, t)| json!({"id": id, "holds": t.label()}))
        .collect();
    state.stage.summary = json!({"end_goal": cfg.end_goal.clone(), "open_request": state.stage.open,
        "due": reason.clone(), "goals": shown.clone(),
        "rest_days": state.stage.rest_until.filter(|r| *r > now).map(|r| (r - now) / DAY)});
    let Some(reason) = reason else {
        return;
    };
    if state.stage.open.is_some() {
        return;
    }
    let signature = format!(
        "{}|{}",
        rows.iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>()
            .join(","),
        goal_reached
    );
    if asked.is_none() && urgent.is_none() {
        if state.stage.rest_until.is_some_and(|r| now < r) {
            return;
        }
        if state.stage.rest_until.is_none()
            && state.stage.asked_for.as_deref() == Some(signature.as_str())
        {
            return;
        }
    }
    let plan_sha = std::fs::read(&plan_path)
        .map(|b| sha256_hex(&b))
        .unwrap_or_default();
    let mut reads = Map::new();
    for (name, args) in [
        ("hoi4_overview", json!({})),
        ("hoi4_diplomacy_countries", json!({"limit": 200})),
    ] {
        let read = tools
            .call(name, &args)
            .unwrap_or_else(|e| json!({"error": e.to_string()}));
        reads.insert(name.to_string(), read);
    }
    reads.insert("hoi4_wars".to_string(), wars.clone());
    let lost: Vec<i64> = list(&wars, "occupied_own_states")
        .iter()
        .filter_map(|r| r["state_id"].as_i64())
        .collect();
    let failed = failures(state, plan, &shown, &lost);
    let n = newest(&dir) + 1;
    let request = json!({"seq": n, "kind": STAGE_DUE, "reason": reason.clone(), "game_hour": now,
        "plan_sha256": plan_sha, "end_goal": cfg.end_goal, "goals": shown,
        "failed": failed, "state": Value::Object(reads)});
    if write_json(&file(&dir, "request", n), &request).is_err() {
        return;
    }
    state.stage.open = Some(n);
    state.stage.open_since = Some(now);
    state.stage.rest_until = None;
    state.stage.asked_for = Some(signature);
    if let Some((_, ops, lost)) = urgent {
        state.stage.lost_asked = state.stage.lost_asked.max(lost.len());
        state.stage.ops_asked.extend(ops);
    }
    crate::watch::feed().note(
        STAGE_DUE,
        false,
        json!({"seq": n, "reason": reason, "game_hour": now}),
    );
}

/// The candidate's checks against the plan in force (bytes): Ok(the changes) or Err((why, stale)).
pub(super) fn check(
    current: &[u8],
    candidate: &Value,
    open: Option<u64>,
) -> std::result::Result<Map<String, Value>, (String, bool)> {
    let seq = candidate["seq"].as_u64();
    if seq.is_none() || seq != open {
        return Err((
            format!("answers request {seq:?}, the open request is {open:?}"),
            false,
        ));
    }
    if candidate["base_sha256"].as_str() != Some(sha256_hex(current).as_str()) {
        return Err((
            "stale_base: the plan changed after the stage was written".into(),
            true,
        ));
    }
    let Some(keys) = candidate["keys"].as_object().filter(|k| !k.is_empty()) else {
        return Err(("keys must be a non-empty object of plan keys".into(), false));
    };
    if let Some(k) = keys.keys().find(|k| RUN_SETTINGS.contains(&k.as_str())) {
        return Err((
            format!("{k} is a run setting: a stage never writes it"),
            false,
        ));
    }
    let plan: Value = serde_json::from_slice(current).unwrap_or(Value::Null);
    let known: Vec<String> = list(&plan, "goals").iter().filter_map(item_id).collect();
    let new_goals = keys
        .get("goals")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter(|g| !g["done"].is_null())
                .filter_map(item_id)
                .filter(|id| !known.contains(id))
                .count()
        })
        .unwrap_or(0);
    if new_goals == 0 {
        return Err((
            "no new goal row with a done predicate: a stage names what finishes it".into(),
            false,
        ));
    }
    Ok(keys.clone())
}

/// Before the executor reads the plan: a candidate stage (RUN/plan.stage.json) applied or
/// refused. The candidate file is consumed either way.
pub(super) fn apply_pending(state: &mut State, plan_path: &Path, now: GameHour) {
    let Some(run) = plan_path.parent() else {
        return;
    };
    let candidate_path = run.join("plan.stage.json");
    let Ok(bytes) = std::fs::read(&candidate_path) else {
        return;
    };
    let _ = std::fs::remove_file(&candidate_path);
    let dir = stage_dir(plan_path);
    let candidate: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let seq = candidate["seq"].as_u64().unwrap_or(0);
    let open = state.stage.open.or_else(|| {
        let n = newest(&dir);
        (n > 0 && !answered(&dir, n)).then_some(n)
    });
    let summary = candidate["summary"].as_str().unwrap_or("").to_string();
    let outcome = {
        let _guard = super::PLAN_WRITE.lock().unwrap_or_else(|p| p.into_inner());
        let current = std::fs::read(plan_path).unwrap_or_default();
        match check(&current, &candidate, open) {
            Err(e) => Err(e),
            Ok(mut keys) => {
                let plans = run.join("plans");
                let k = std::fs::read_dir(&plans).map(|d| d.count()).unwrap_or(0) + 1;
                let kept = std::fs::create_dir_all(&plans)
                    .and_then(|_| std::fs::write(plans.join(format!("plan.v{k}.json")), &current));
                if let Err(e) = kept {
                    Err((format!("the plan in force could not be kept: {e}"), false))
                } else {
                    let plan: Value = serde_json::from_slice(&current).unwrap_or(Value::Null);
                    let mut meta = plan["_meta"].clone();
                    if !meta.is_object() {
                        meta = json!({});
                    }
                    let mut stages = meta["stages"].as_array().cloned().unwrap_or_default();
                    stages.push(json!({"seq": seq, "summary": summary, "game_hour": now,
                        "kept_as": format!("plans/plan.v{k}.json"),
                        "keys": keys.keys().cloned().collect::<Vec<_>>()}));
                    meta["stages"] = json!(stages);
                    keys.insert("_meta".into(), meta);
                    super::merge_plan_locked(plan_path, &keys)
                        .map(|_| (k, keys.keys().cloned().collect::<Vec<_>>()))
                        .map_err(|e| (e.to_string(), false))
                }
            }
        }
    };
    match outcome {
        Ok((version, keys)) => {
            // request to applied, in wall minutes (the answer's bound is measured by it)
            let minutes =
                wall_age(&file(&dir, "request", seq)).map(|s| (s as f64 / 6.0).round() / 10.0);
            let _ = write_json(
                &file(&dir, "applied", seq),
                &json!({"seq": seq, "game_hour": now, "summary": summary, "keys": keys,
                    "kept_as": format!("plans/plan.v{version}.json"),
                    "request_to_applied_minutes": minutes}),
            );
            let brief = candidate["brief_changed"] == json!(true);
            crate::watch::feed().note(
                PLAN_REVISED,
                true,
                json!({"seq": seq, "version": version + 1, "summary": summary,
                    "brief_changed": brief, "game_hour": now,
                    "request_to_applied_minutes": minutes}),
            );
            wake(
                state,
                "stage",
                format!("plan_revised:{seq}"),
                format!("The next stage is in the plan: {summary}. Re-read the plan's goals (hoi4_plan get) and RUN/plan.brief.md once; the executor already follows it."),
                json!({"seq": seq, "keys": keys}),
            );
            state.stage.open = None;
            state.stage.asked_for = None;
            state.stage.judged = None;
        }
        Err((why, true)) => {
            // the writer rebuilds on the new plan: the request stays open
            let _ = write_json(
                &file(&dir, "stale", seq),
                &json!({"seq": seq, "why": why, "game_hour": now}),
            );
        }
        Err((why, false)) => {
            if seq > 0 && Some(seq) == open {
                let _ = write_json(
                    &file(&dir, "refused", seq),
                    &json!({"seq": seq, "why": why, "by": "executor", "game_hour": now}),
                );
            } else {
                crate::watch::feed().note(
                    STAGE_REFUSED,
                    false,
                    json!({"seq": seq, "why": why, "game_hour": now}),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Result;

    struct Reads;
    impl Tools for Reads {
        fn call(&self, name: &str, _args: &Value) -> Result<Value> {
            Ok(json!({"tool": name}))
        }
    }

    fn run_dir(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("hoi4-stage-{name}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_plan(dir: &Path, plan: &Value) -> PathBuf {
        let path = dir.join("plan.json");
        std::fs::write(&path, serde_json::to_vec_pretty(plan).unwrap()).unwrap();
        path
    }

    fn state_for(path: &Path, phase: &str) -> State {
        let mut state = State::default();
        state.stage.path = Some(path.to_path_buf());
        state.strategy.phase = Some((phase.to_string(), 0));
        state
    }

    fn read(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    /// Re-planning's readiness (coordinator 9, 10 Dec): a campaign without continuous planning, or
    /// with no or a dead stage writer, is named once; a test plan is not judged; ready clears it.
    #[test]
    fn replanning_unready_is_named_once_by_its_cause() {
        let dir = run_dir("unready");
        let path = write_plan(&dir, &json!({}));
        let off = json!({});
        assert!(unready(&off, Some(&path))
            .unwrap()
            .contains("continuous planning is off"));
        assert_eq!(
            unready(&json!({"_validator": {"mode": "test"}}), Some(&path)),
            None
        );
        let on = json!({"continuous": {"enabled": true}});
        assert!(unready(&on, Some(&path)).unwrap().contains("not running"));
        std::fs::create_dir_all(dir.join("stage")).unwrap();
        let beat = dir.join("stage").join(WRITER_FILE);
        std::fs::write(&beat, "{}").unwrap();
        assert_eq!(unready(&on, Some(&path)), None);
        let old =
            std::time::SystemTime::now() - std::time::Duration::from_secs(WRITER_STALE_SECS + 60);
        std::fs::File::options()
            .write(true)
            .open(&beat)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(unready(&on, Some(&path)).unwrap().contains("dead"));
        let mut state = State::default();
        for h in 0..5 {
            assert!(unready_told(&mut state, &off, Some(&path), h, false).is_some());
        }
        let wakes = |s: &State| {
            s.gave_up
                .iter()
                .filter(|w| w["reason"] == json!("replanning_unready"))
                .count()
        };
        assert_eq!(wakes(&state), 1);
        std::fs::write(&beat, "{}").unwrap();
        assert_eq!(unready_told(&mut state, &on, Some(&path), 6, false), None);
        assert!(unready_told(&mut state, &off, Some(&path), 7, false).is_some());
        assert_eq!(wakes(&state), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// J2f (11 Dec 2026, R-q8): supervisor.log 'ready' 1796945832.894 (executor on), then
    /// 'stage_writer' 1796945832.924; the feed's first row said "the stage writer is not running"
    /// and the player was woken, though writer.json beat to the end (last 1796946123). In the
    /// start-up grace no heartbeat is not told; a told failure that clears says so.
    #[test]
    fn j2f_a_starting_writer_is_not_missing_and_a_cleared_failure_is_said() {
        let dir = run_dir("startup");
        let path = write_plan(&dir, &json!({}));
        let on = json!({"continuous": {"enabled": true}});
        let mut state = State::default();
        let wakes = |s: &State| {
            s.gave_up
                .iter()
                .filter(|w| w["reason"] == json!("replanning_unready"))
                .count()
        };
        assert!(unready_told(&mut state, &on, Some(&path), 0, true).is_some());
        assert_eq!(wakes(&state), 0, "the writer is starting");
        std::fs::create_dir_all(dir.join("stage")).unwrap();
        std::fs::write(dir.join("stage").join(WRITER_FILE), "{}").unwrap();
        assert_eq!(unready_told(&mut state, &on, Some(&path), 1, true), None);
        assert!(
            !state.done.contains_key("replan:ready_again"),
            "nothing was told"
        );
        // past the grace with no heartbeat: told once, and cleared aloud when it beats
        std::fs::remove_file(dir.join("stage").join(WRITER_FILE)).unwrap();
        *state.done.get_mut(FIRST_CHECK).unwrap() -= WRITER_STARTUP_GRACE + 1;
        assert!(unready_told(&mut state, &on, Some(&path), 2, true).is_some());
        assert_eq!(wakes(&state), 1);
        std::fs::write(dir.join("stage").join(WRITER_FILE), "{}").unwrap();
        assert_eq!(unready_told(&mut state, &on, Some(&path), 3, true), None);
        assert_eq!(state.done.get("replan:ready_again"), Some(&3));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn due_needs_every_judgeable_row_true_and_waits_on_unknown() {
        let t = |v: &[Truth]| -> Vec<(String, Truth)> {
            v.iter()
                .enumerate()
                .map(|(i, t)| (format!("g{i}"), *t))
                .collect()
        };
        assert_eq!(
            due(&t(&[Truth::True, Truth::True]), false),
            Some("all_goals_done")
        );
        assert_eq!(due(&t(&[Truth::True, Truth::False]), false), None);
        assert_eq!(due(&t(&[Truth::True, Truth::Unknown]), false), None);
        assert_eq!(due(&t(&[]), false), Some("no_open_goals"));
        assert_eq!(due(&t(&[Truth::False]), true), Some("goal_reached"));
    }

    #[test]
    fn off_unless_enabled_and_nothing_is_written() {
        let dir = run_dir("off");
        let plan = json!({"goals": [{"id": "g1", "done": "phase:p1"}]});
        let path = write_plan(&dir, &plan);
        let mut state = state_for(&path, "p1");
        step(&mut state, &Reads, &plan, 100);
        assert!(!dir.join("stage").exists());
        assert!(!ask(&path, "stuck").unwrap());
    }

    #[test]
    fn a_finished_stage_writes_one_request_with_reads_and_the_plan_hash() {
        let dir = run_dir("due");
        let plan = json!({"continuous": {"enabled": true},
            "goals": [{"id": "g1", "done": "phase:p1"}, {"id": "aim", "aim": "no predicate"}]});
        let path = write_plan(&dir, &plan);
        let mut state = state_for(&path, "p1");
        step(&mut state, &Reads, &plan, 100);
        let request = read(&dir.join("stage/request-1.json"));
        assert_eq!(request["reason"], "all_goals_done");
        assert_eq!(request["end_goal"], DEFAULT_END_GOAL);
        assert_eq!(
            request["plan_sha256"],
            sha256_hex(&std::fs::read(&path).unwrap())
        );
        assert_eq!(request["state"]["hoi4_wars"]["tool"], "hoi4_wars");
        assert_eq!(request["goals"][0]["id"], "g1");
        // the same finished stage is asked for once, also after the cadence
        step(&mut state, &Reads, &plan, 100 + 7 * DAY);
        assert!(!dir.join("stage/request-2.json").exists());
    }

    #[test]
    fn an_open_goal_writes_nothing_and_the_player_request_writes_at_once() {
        let dir = run_dir("open");
        let plan = json!({"continuous": {"enabled": true},
            "goals": [{"id": "g1", "done": "phase:p2"}]});
        let path = write_plan(&dir, &plan);
        let mut state = state_for(&path, "p1");
        step(&mut state, &Reads, &plan, 100);
        assert!(!dir.join("stage/request-1.json").exists());
        assert!(ask(&path, "the stage ended early").unwrap());
        step(&mut state, &Reads, &plan, 101);
        let request = read(&dir.join("stage/request-1.json"));
        assert_eq!(request["reason"], "player_request: the stage ended early");
        assert!(!dir.join("stage/ask.json").exists());
    }

    fn candidate(seq: u64, base: &[u8], keys: Value) -> Value {
        json!({"seq": seq, "base_sha256": sha256_hex(base), "summary": "next: USA", "keys": keys})
    }

    #[test]
    fn a_good_stage_is_merged_kept_and_announced() {
        let dir = run_dir("apply");
        let plan = json!({"continuous": {"enabled": true}, "research_path": ["a"],
            "goals": [{"id": "g1", "done": "phase:p1"}]});
        let path = write_plan(&dir, &plan);
        let mut state = state_for(&path, "p1");
        step(&mut state, &Reads, &plan, 100);
        let base = std::fs::read(&path).unwrap();
        let keys = json!({"goals": [{"id": "g1", "done": "phase:p1"},
            {"id": "g2", "done": "capitulated:XXX", "by": "1943.1.1"}],
            "war": {"enemies": ["XXX"]}});
        std::fs::write(
            dir.join("plan.stage.json"),
            serde_json::to_vec(&candidate(1, &base, keys)).unwrap(),
        )
        .unwrap();
        apply_pending(&mut state, &path, 120);
        let now = read(&path);
        assert_eq!(now["goals"][1]["id"], "g2");
        assert_eq!(now["war"]["enemies"][0], "XXX");
        assert_eq!(now["research_path"][0], "a");
        assert_eq!(now["_meta"]["stages"][0]["seq"], 1);
        assert_eq!(std::fs::read(dir.join("plans/plan.v1.json")).unwrap(), base);
        assert!(dir.join("stage/applied-1.json").exists());
        assert!(!dir.join("plan.stage.json").exists());
        assert!(state.stage.open.is_none());
        assert!(state
            .gave_up
            .iter()
            .any(|a| a["reason"] == "plan_revised:1"));
    }

    /// THE ANSWER'S BOUND (coordinator 9, 10 Dec; J2c: request-1 answered after 10.4 wall
    /// minutes, after the leg had ended): past `answer_minutes` the run is told once that the
    /// executor's own rules act; the late answer is still applied on its base, and the applied
    /// record carries the request-to-applied minutes.
    #[test]
    fn a_late_answer_is_told_once_and_still_applied_on_its_base_with_its_minutes() {
        let dir = run_dir("late");
        let plan = json!({"continuous": {"enabled": true, "answer_minutes": 2},
            "goals": [{"id": "g1", "done": "phase:p1"}]});
        let path = write_plan(&dir, &plan);
        let mut state = state_for(&path, "p1");
        step(&mut state, &Reads, &plan, 100);
        let request = dir.join("stage/request-1.json");
        assert!(request.exists());
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7 * 60);
        std::fs::File::options()
            .write(true)
            .open(&request)
            .unwrap()
            .set_modified(old)
            .unwrap();
        for h in 0..4 {
            step(&mut state, &Reads, &plan, 101 + h);
        }
        let late = |s: &State| {
            s.gave_up
                .iter()
                .filter(|a| a["reason"] == "stage_late:1")
                .count()
        };
        assert_eq!(late(&state), 1);
        assert_eq!(state.stage.open, Some(1));
        let base = std::fs::read(&path).unwrap();
        let keys = json!({"goals": [{"id": "g1", "done": "phase:p1"},
            {"id": "g2", "done": "capitulated:XXX", "by": "1943.1.1"}]});
        std::fs::write(
            dir.join("plan.stage.json"),
            serde_json::to_vec(&candidate(1, &base, keys)).unwrap(),
        )
        .unwrap();
        apply_pending(&mut state, &path, 120);
        let applied = read(&dir.join("stage/applied-1.json"));
        let minutes = applied["request_to_applied_minutes"]
            .as_f64()
            .unwrap_or(0.0);
        assert!((6.5..8.0).contains(&minutes), "{applied}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_stale_base_keeps_the_request_open_and_a_bad_stage_is_refused_and_rests() {
        let dir = run_dir("refuse");
        let plan = json!({"continuous": {"enabled": true, "retry_days": 10},
            "goals": [{"id": "g1", "done": "phase:p1"}]});
        let path = write_plan(&dir, &plan);
        let mut state = state_for(&path, "p1");
        step(&mut state, &Reads, &plan, 100);
        let good = json!({"goals": [{"id": "g2", "done": "capitulated:XXX"}]});
        std::fs::write(
            dir.join("plan.stage.json"),
            serde_json::to_vec(&candidate(1, b"another plan", good)).unwrap(),
        )
        .unwrap();
        apply_pending(&mut state, &path, 110);
        assert!(dir.join("stage/stale-1.json").exists());
        assert_eq!(state.stage.open, Some(1));
        // a stage that writes a run setting is refused; the executor notices it once and rests
        let base = std::fs::read(&path).unwrap();
        let bad = json!({"active": false, "goals": [{"id": "g2", "done": "capitulated:XXX"}]});
        std::fs::write(
            dir.join("plan.stage.json"),
            serde_json::to_vec(&candidate(1, &base, bad)).unwrap(),
        )
        .unwrap();
        apply_pending(&mut state, &path, 111);
        assert!(dir.join("stage/refused-1.json").exists());
        assert_eq!(read(&path), plan);
        step(&mut state, &Reads, &plan, 112);
        assert!(state.stage.open.is_none());
        assert!(state
            .gave_up
            .iter()
            .any(|a| a["reason"] == "stage_refused:1"));
        step(&mut state, &Reads, &plan, 112 + 9 * DAY);
        assert!(!dir.join("stage/request-2.json").exists());
        step(&mut state, &Reads, &plan, 112 + 10 * DAY);
        assert!(dir.join("stage/request-2.json").exists());
    }

    #[test]
    fn a_stage_without_a_new_judgeable_goal_is_refused() {
        let plan = json!({"goals": [{"id": "g1", "done": "phase:p1"}]});
        let bytes = serde_json::to_vec(&plan).unwrap();
        let same = candidate(
            3,
            &bytes,
            json!({"goals": [{"id": "g1", "done": "phase:p1"},
            {"id": "aim", "aim": "conquer"}]}),
        );
        let (why, stale) = check(&bytes, &same, Some(3)).unwrap_err();
        assert!(!stale);
        assert!(why.contains("no new goal"));
        let other = candidate(2, &bytes, json!({"goals": [{"id": "g9", "done": "x:y"}]}));
        assert!(check(&bytes, &other, Some(3)).is_err());
    }
}
