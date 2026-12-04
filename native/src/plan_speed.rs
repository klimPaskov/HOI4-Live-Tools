//! Game speed by the war the country manages (rule `speed`, manage.off "speed"; plan key
//! `speed` {"peace": 3, "war": 2} in the game's own speeds 1-5, defaults 3 and 2).
//!
//! Owner, 23 Nov 2026: while the country only builds its economy and army, the game's speed 3
//! is the default; while it has a war to manage, speed 2. Value judgement: at war an order and
//! its read-back cost about a game day each at speed 3, and the war's orders are the ones whose
//! timing decides battles; in peace the same delay costs nothing that compounds. In multiplayer
//! the human sets the pace: the rule sets the speed only when the phase changes (a war to manage
//! begins or ends), remembers what it set, and when a human changes the speed inside the phase
//! (higher or lower) it never sets it again for that phase: it tells the player once (a note in
//! the run result's `manage.speed` and a `wake_player` alarm; the server has no in-game chat
//! tool) and plays on. It never pauses or unpauses.
//!
//! Four levels by the WEIGHT of what is due (owner, 23 Nov 2026: "Sometimes the agent should
//! bump it to 4 speed as well"; "4 speed is not only when there is nothing to do, but only like
//! minor actions, like choosing a focus, choosin a research, spending pp, etc"; "speed 5 is fine
//! too for long empty stretches"):
//!   2  a war is managed (below);
//!   3  HEAVY peace work under way (plan_run.rs LANE_WEIGHT: production and construction rework,
//!      army layout, templates, training, air and navy setup, an operation preparing): heavy
//!      actions on HEAVY_DAYS distinct days of the last HEAVY_WINDOW, or an operation preparing.
//!      Only work that took effect counts: a lane turn whose every order the game refused did
//!      nothing (plan_run.rs `Round::worked`). A lone heavy order is done at 4;
//!   4  the normal speed while only MINOR one-click actions come due (a focus, a research, a law
//!      or advisor, a decision, an officer-corps or doctrine pick, an event, a design-company
//!      trait): the executor does them at 4 on their day;
//!   5  a long empty stretch: no heavy work under way, no lane acted for EMPTY_QUIET, no NEW
//!      omission (a standing one that no lane acts on is the player's, not the executor's work),
//!      and the next thing the executor knows it will act on (a research slot or the focus
//!      completing, by the durations it has seen; a date of the plan) far enough off that speed 5
//!      holds for at least the dwell before it steps down FAR_LEAVE ahead of that thing.
//!
//! SPEED-1 (owner, 4 Dec 2026, film179: "just sits doing nothing on speed 3"): 1936.01-1938.09
//! in peace, alone, ran at 3 for 84% of the speed reads and never at 5: speed 3 held while ANY
//! heavy action fell in the last two weeks (one refused trade or design order was enough; 4 came
//! only after 14 days without one, so from 1937.08 it never came), speed 5 needed the next
//! research or focus pick more than 60 days off (picks came every 21 days) and no open omission
//! (standing alerts stayed open all run). Replayed on film179's records the rule below gives
//! about 18% at 3, 80% at 4, 1% at 5 (e186/replay186.py).
//! Hysteresis: a faster speed (3 -> 4, 4 -> 5) is taken at most once per RISE_HOLD after the last
//! change; a slower one at once (heavy work starts, a lane acts during 5, a war).
//!
//! A war to manage (value judgement): an operation of ours executing (from its execution
//! until it ends), a war an operation names declared within the last week (the declaration
//! before the operation executes), or being attacked: our casualties rose or an own state was
//! lost within the last week. A border with a country at war where nothing happens (holds
//! facing each other, no losses for a week: the phoney war with France from September 1939) is
//! peace for this rule: the speed of building the economy and the army. (w46c1, 23 Nov 2026:
//! the bordering enemy alone made the whole phoney war a "war" from the first tick.)
//!
//! A human's change is a speed read while the game runs that differs from what the rule set,
//! when the reading before it was also running at the rule's speed. A different speed after a
//! pause (the launcher's or the harness's own unpause, its start speed) is not a human's choice:
//! the rule sets its speed again. While paused the rule waits and its phase speed stays due.
//!
//! Speeds: `hoi4_time` and `hoi4_overview` count from 0 (internal speed 0-4 = the game's 1-5):
//! the game's speed 3 is internal 2. Done-memory (cleared on a phase change):
//! `spd:phase:<peace|war>`, `spd:set:<internal>` (the rule's speed this phase), `spd:human`,
//! `spd:last:<internal>:<1 running|0 paused>` (the reading before). Kept across phases:
//! `spdw:fight` (the last loss seen), `spdw:own` (own losses at the last read), `spdw:occ:<state>`,
//! `spdw:calm:<TAG>` (an operation's enemy seen not at war), `spdw:new:<TAG>` (its war began).
use super::{list, strings, GameHour, State, Tools};
use crate::error::Result;
use serde_json::{json, Value};

const RULE: &str = "speed";
/// How often the phase is read (game hours): a declaration is seen within a quarter of a day.
const READ_HOURS: GameHour = 6;
/// A loss, an own state lost or a planned war declared counts this long (a game week).
const QUIET: GameHour = 7 * 24;
/// STABILITY (owner, 23 Nov 2026: "make sure that it wouldn't be constant switching of speed, i
/// don't want it to go from 4 then to 3 every few seconds. It still has to be somewhat stable"):
/// a speed, once set, holds at least DWELL_GAME of game time and DWELL_REAL of real time; only a
/// war (declared by us or on us, an operation executing) steps down at once, and speed 5 steps
/// down at once before its next due thing (a game day passes in under a second there).
const DWELL_GAME: GameHour = 14 * 24;
/// The real-time half of the dwell (seconds).
const DWELL_REAL: i64 = 90;
/// A guard for the owner's stability requirement, not a play rule: at most this many speed
/// changes in a game year outside war starts and ends; once spent, the speed stays until the next
/// year (speed 5's step down and the war's changes are always allowed). A breach shows in the
/// sitrep's CLEANLINESS block.
const YEAR_BUDGET: i64 = 6;
/// Heavy work looked at over this window: speed 3 stays while any heavy action fell inside it
/// (no 4-3-4 over a stretch of recurring heavy work)...
const HEAVY_WINDOW: GameHour = 14 * 24;
/// ...and speed 4 steps down to 3 only for heavy work on at least this many distinct days of the
/// window (a single short heavy task is done at 4).
const HEAVY_DAYS: usize = 3;
/// Speed 5 needs this long without any lane acting.
const EMPTY_QUIET: GameHour = 2 * 24;
/// From speed 5 back down this long before the next known thing: the estimate of a research's
/// end is the last duration seen, so the margin covers its error (at speed 5 the executor ticks
/// about once a game day, so the step down itself needs one or two).
const FAR_LEAVE: GameHour = 10 * 24;
/// Speed 5 starts only when it can hold for the dwell before its step down: the next known
/// thing further than FAR_LEAVE + DWELL_GAME. Rare by the work itself (a pick every few weeks
/// keeps 4) and by the year's change budget.
const FAR_ENTER: GameHour = FAR_LEAVE + DWELL_GAME;

/// MANAGEMENT LOAD (owner, 23 Nov 2026: "5 speed is logical for like smaller countries or like
/// isolated countries, where there isn't much to manage. And later in the game when everything
/// is built up then it makes sense to continue with lower speeds"): the real seconds of executor
/// work per game day (every lane's actions, measured) against the real seconds a game day lasts
/// at a speed (measured by this rule's reads, these defaults until measured). A speed is light
/// enough when the work takes at most LOAD_SHARE of its day: the rest is left for the reads, the
/// player and the unexpected. No country or date in the rule: a small country has little load
/// and may run faster; a built-up one has a steady stream and stays at 3.
const DAY_MS_DEFAULT: [i64; 5] = [6000, 3000, 1800, 900, 300];
/// The share of a game day the executor's work may take at a speed.
const LOAD_SHARE: f64 = 0.5;
/// The load is looked at over this window for 4 and over FAR_LOAD_WINDOW for 5.
const LOAD_WINDOW: GameHour = 14 * 24;
const FAR_LOAD_WINDOW: GameHour = 56 * 24;

/// Real milliseconds a game day lasts at game speed `speed` (1-5): measured, else the default.
fn day_ms(state: &State, speed: i64) -> f64 {
    state
        .done
        .get(&format!("spdw:dayms:{speed}"))
        .copied()
        .unwrap_or(DAY_MS_DEFAULT[(speed.clamp(1, 5) - 1) as usize]) as f64
}

/// Whether the measured load leaves the executor time at game speed `speed`; pure but for reads.
fn light_at(state: &State, speed: i64, now: GameHour, window: GameHour) -> bool {
    state.round.load(now, window) * 1000.0 <= LOAD_SHARE * day_ms(state, speed)
}

/// Learns how long a game day lasts at the speed the game ran at between two reads (both running
/// at the same speed): a mean that moves a quarter of the way to each new measurement.
fn learn_day(state: &mut State, speed: i64, running: bool, now: GameHour, real_ms: i64) {
    let last = state.done.get("spdw:read_at").copied();
    let last_real = state.done.get("spdw:read_ms").copied();
    let last_speed = state.done.get("spdw:read_speed").copied();
    if let (Some(at), Some(ms), Some(sp)) = (last, last_real, last_speed) {
        if running && sp == speed && now > at && real_ms > ms {
            let per_day = (real_ms - ms) as f64 / ((now - at) as f64 / 24.0);
            if per_day > 10.0 && per_day < 60_000.0 {
                let key = format!("spdw:dayms:{speed}");
                let old = state.done.get(&key).map_or(per_day, |v| *v as f64);
                state.done.insert(key, (old * 0.75 + per_day * 0.25) as i64);
            }
        }
    }
    state.done.insert("spdw:read_at".into(), now);
    state.done.insert("spdw:read_ms".into(), real_ms);
    state
        .done
        .insert("spdw:read_speed".into(), if running { speed } else { -1 });
}

/// Wall-clock seconds (a test sets its own clock).
/// Wall-clock milliseconds (a test sets its own clock).
fn real_ms() -> i64 {
    real_secs() * 1000
}

#[cfg(not(test))]
fn real_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The operations of the plan that execute now (executed, not ended), from the executor's
/// memory (`op:<id>:exec` without `op:<id>:end`); pure.
pub(super) fn executing_operations(state: &State) -> Vec<String> {
    let mut out: Vec<String> = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix("op:")?.strip_suffix(":exec"))
        .filter(|id| !id.contains(':'))
        .filter(|id| !state.done.contains_key(&format!("op:{id}:end")))
        .map(str::to_string)
        .collect();
    out.sort();
    out
}

/// The enemies at war (not won) from a hoi4_wars read; pure.
pub(super) fn enemies_at_war(wars: &Value) -> Vec<String> {
    let won: Vec<&str> = list(&wars["wars"], "wars_won")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    list(&wars["wars"], "enemies")
        .iter()
        .filter_map(|t| t.as_str().or_else(|| t["tag"].as_str()).map(str::to_string))
        .filter(|t| !won.contains(&t.as_str()))
        .collect()
}

/// Updates the memory of what happened (losses, own states lost, planned wars declared) and
/// says why there is a war to manage now, or None; `stats` is a hoi4_war_stats read (None when
/// unread).
pub(super) fn war_reason(
    state: &mut State,
    plan: &Value,
    wars: &Value,
    stats: Option<&Value>,
    now: GameHour,
) -> Option<String> {
    let at_war = enemies_at_war(wars);
    // a planned war declared: an operation's enemy seen not at war before, at war now
    let planned: Vec<String> = list(plan, "operations")
        .iter()
        .flat_map(|op| strings(op, "enemies"))
        .collect();
    for tag in &planned {
        let calm = format!("spdw:calm:{tag}");
        let new = format!("spdw:new:{tag}");
        if !at_war.contains(tag) {
            state.done.insert(calm, now);
            state.done.remove(&new);
        } else if state.done.contains_key(&calm) {
            state.done.entry(new).or_insert(now);
        }
    }
    // being attacked: own losses rose, an own state was lost
    if let Some(own) = stats
        .and_then(super::plan_military::losses_by_enemy)
        .map(|l| l.values().map(|(o, _)| *o).sum::<f64>())
    {
        let own = own.round() as GameHour;
        let before = state.done.insert("spdw:own".into(), own);
        if before.is_some_and(|b| own > b) {
            state.done.insert("spdw:fight".into(), now);
        }
    }
    for occ in list(wars, "occupied_own_states") {
        let Some(id) = occ["state_id"].as_i64().or_else(|| occ.as_i64()) else {
            continue;
        };
        if state.done.insert(format!("spdw:occ:{id}"), now).is_none() {
            state.done.insert("spdw:fight".into(), now);
        }
    }
    let ops = executing_operations(state);
    if !ops.is_empty() {
        return Some(format!("operation {} executes", ops.join(", ")));
    }
    // a dated declaration from DECLARE_LEAD before its day until it is out: the opening is war
    // work (t1939l, 24 Nov 2026: the rule went 3 -> 4 "with only minor work due" eight days after
    // the Polish declaration's date while one slow step held the war's start)
    if let Some(tag) = dated_declaration_near(plan, &at_war, now) {
        return Some(format!("the declaration on {tag} is due"));
    }
    let declared: Vec<&String> = planned
        .iter()
        .filter(|t| {
            state
                .done
                .get(&format!("spdw:new:{t}"))
                .is_some_and(|at| now - *at < QUIET)
        })
        .collect();
    if !declared.is_empty() {
        return Some(format!(
            "the war with {} was declared this week",
            declared
                .iter()
                .map(|t| t.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if state
        .done
        .get("spdw:fight")
        .is_some_and(|at| now - *at < QUIET)
        && !at_war.is_empty()
    {
        return Some(format!(
            "it is attacked (losses or an own state lost this week; at war with {})",
            at_war.join(", ")
        ));
    }
    None
}

/// The game speed (1-5) the plan wants for a phase (`war`, `peace`, `wait`, `far`): war and
/// peace never above 3, waiting never above 4; pure.
pub(super) fn wanted(plan: &Value, phase: &str) -> i64 {
    let (default, max) = match phase {
        "war" => (2, 3),
        "wait" => (4, 4),
        "far" => (5, 5),
        _ => (3, 3),
    };
    plan["speed"][phase]
        .as_i64()
        .unwrap_or(default)
        .clamp(1, max)
}

/// What the rule reads for the phase without a war (see `next_phase`).
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Calm {
    /// Heavy actions that took effect on HEAVY_DAYS distinct days of the window, or an operation
    /// prepares: heavy work under way (a lone heavy order is done at 4).
    pub heavy_sustained: bool,
    /// Speed 5 may start: alone (no human), no heavy work, no lane acted for EMPTY_QUIET, no new
    /// omission, the next due thing further than FAR_ENTER.
    pub far_ok: bool,
    /// Speed 5 must end: heavy work took effect since it began, a new omission opened, or the
    /// next due thing is within FAR_LEAVE (or unknown). A minor order that comes up at 5 is done
    /// at 5 (no step down and back up for one click: the owner's "no switching every few
    /// seconds").
    pub far_exit: bool,
    /// The dwell is over and the year's budget is not spent.
    pub may_change: bool,
    /// The dwell is over (the budget aside): enough for 3 to step up once no heavy work is under
    /// way. A spent budget holds a faster speed against new work, never speed 3 against an end
    /// of work (film179 replayed: a budget spent by May held 3 to the year's end).
    pub dwell_over: bool,
    /// The measured load leaves the executor time at speed 4.
    pub light: bool,
}

/// The next phase: `war` (2), `peace` (3, heavy work), `wait` (4, minor work), `far` (5, a long
/// empty stretch); `now_phase` None before the first phase; pure.
pub(super) fn next_phase(now_phase: Option<&str>, war: bool, c: Calm) -> &'static str {
    if war {
        return "war";
    }
    let calm = || {
        if c.heavy_sustained || !c.light {
            "peace"
        } else if c.far_ok {
            "far"
        } else {
            "wait"
        }
    };
    match now_phase {
        // the first phase, and the end of a war: what the work wants now
        None | Some("war") => calm(),
        Some("far") if c.far_exit => {
            if c.heavy_sustained || !c.light {
                "peace"
            } else {
                "wait"
            }
        }
        Some("far") => "far",
        Some("wait") if !c.may_change => "wait",
        Some("wait") if c.heavy_sustained || !c.light => "peace",
        Some("wait") if c.far_ok => "far",
        Some("wait") => "wait",
        _ if !c.dwell_over || c.heavy_sustained || !c.light => "peace",
        _ if c.far_ok && c.may_change => "far",
        _ => "wait",
    }
}

/// Game hours to every future date in the plan, from any string value; pure.
/// How long before a dated declaration its opening counts as war work (game hours).
pub(super) const DECLARE_LEAD: GameHour = 3 * 24;
/// How long after its date a declaration not yet out still counts as due (game hours).
const DECLARE_TAIL: GameHour = 30 * 24;

/// The target of a planned declaration (`diplomacy` rows with action `declare`) whose earliest
/// date clause lies within DECLARE_LEAD ahead of `now` or up to DECLARE_TAIL behind it, while the
/// target is not at war with us yet. Pure.
pub(super) fn dated_declaration_near(
    plan: &Value,
    at_war: &[String],
    now: GameHour,
) -> Option<String> {
    dated_declarations(plan, at_war, now, DECLARE_LEAD, DECLARE_TAIL)
        .into_iter()
        .next()
}

/// The targets of the planned declarations whose latest date clause lies within `lead` game
/// hours ahead of `now` or up to `tail` behind it, the targets in `at_war` left out. Pure.
pub(super) fn dated_declarations(
    plan: &Value,
    at_war: &[String],
    now: GameHour,
    lead: GameHour,
    tail: GameHour,
) -> Vec<String> {
    let mut out = Vec::new();
    for row in list(plan, "diplomacy") {
        if row["action"].as_str() != Some("declare") {
            continue;
        }
        let target = row["target"].as_str().unwrap_or_default();
        if target.is_empty() || at_war.iter().any(|t| t == target) {
            continue;
        }
        let mut at: Vec<GameHour> = Vec::new();
        // the game hours of its date clauses ("date >= Y.M.D", "date:Y.M.D")
        date_clauses(&row["when"], &mut at);
        let Some(day) = at.into_iter().max() else {
            continue;
        };
        if now + lead >= day && now <= day + tail {
            out.push(target.to_string());
        }
    }
    out
}

fn date_clauses(when: &Value, out: &mut Vec<GameHour>) {
    match when {
        Value::String(t) => {
            let t = t.trim();
            if let Some(rest) = t.strip_prefix("date") {
                let rest = rest.trim_start_matches([' ', ':', '>', '=']);
                if let Some(h) = super::date_hour(rest) {
                    out.push(h);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| date_clauses(v, out)),
        Value::Object(map) => map.values().for_each(|v| date_clauses(v, out)),
        _ => {}
    }
}

fn plan_dates(plan: &Value, now: GameHour, out: &mut Vec<GameHour>) {
    match plan {
        Value::String(t) => {
            let t = t
                .trim_start_matches("date:")
                .trim_start_matches(">=")
                .trim();
            if t.len() >= 8 && t.as_bytes()[4] == b'.' {
                if let Some(h) = super::date_hour(t).filter(|h| *h > now) {
                    out.push(h - now);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| plan_dates(v, now, out)),
        Value::Object(map) => map.values().for_each(|v| plan_dates(v, now, out)),
        _ => {}
    }
}

/// Game hours to the next thing the executor knows it will act on, from memory reads (research
/// slots and the focus, by the durations seen in this run) and the plan's dates; None when one
/// of them cannot be told (an empty slot or no focus is due now: 0). Remembers what it saw:
/// `spdr:<slot>:<tech>` / `spdf:<focus>` first seen, `spdr:obs` / `spdf:obs` the last
/// duration seen.
fn next_due(state: &mut State, tools: &dyn Tools, plan: &Value, now: GameHour) -> Option<GameHour> {
    let mut due: Vec<GameHour> = Vec::new();
    let research = tools.call("hoi4_research", &json!({})).ok()?;
    let mut seen: Vec<String> = Vec::new();
    for (i, slot) in list(&research, "slots").iter().enumerate() {
        let Some(tech) = slot["researching"].as_str() else {
            due.push(0);
            continue;
        };
        let key = format!("spdr:{i}:{tech}");
        let first = *state.done.entry(key.clone()).or_insert(now);
        seen.push(key);
        due.push(
            state
                .done
                .get("spdr:obs")?
                .saturating_sub(now - first)
                .max(0),
        );
    }
    // a slot whose technology changed: its duration is the latest seen
    let gone: Vec<(String, GameHour)> = state
        .done
        .iter()
        .filter(|(k, _)| k.starts_with("spdr:") && *k != "spdr:obs" && !seen.contains(k))
        .map(|(k, at)| (k.clone(), *at))
        .collect();
    for (k, at) in gone {
        state.done.remove(&k);
        if now - at > 24 {
            state.done.insert("spdr:obs".into(), now - at);
        }
    }
    let focus = tools
        .call("hoi4_focus_completed", &json!({"limit": 1}))
        .ok()?;
    match focus["active_key"].as_str() {
        Some(active) => {
            let key = format!("spdf:{active}");
            let gone: Vec<(String, GameHour)> = state
                .done
                .iter()
                .filter(|(k, _)| k.starts_with("spdf:") && *k != "spdf:obs" && **k != key)
                .map(|(k, at)| (k.clone(), *at))
                .collect();
            for (k, at) in gone {
                state.done.remove(&k);
                if now - at > 24 {
                    state.done.insert("spdf:obs".into(), now - at);
                }
            }
            let first = *state.done.entry(key).or_insert(now);
            due.push(
                state
                    .done
                    .get("spdf:obs")?
                    .saturating_sub(now - first)
                    .max(0),
            );
        }
        None => due.push(0),
    }
    plan_dates(plan, now, &mut due);
    due.into_iter().min()
}

/// When the run's player (any caller outside the executor) last sent `hoi4_time`.
static AGENT_SPEED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
/// How long after the player's `hoi4_time` a speed change counts as the agent's (wall time).
const AGENT_SPEED_WINDOW: std::time::Duration = std::time::Duration::from_secs(600);

/// Called by the server for a `hoi4_time` call that does not come from the executor.
pub fn note_agent_speed() {
    if let Ok(mut slot) = AGENT_SPEED.lock() {
        *slot = Some(std::time::Instant::now());
    }
}

fn agent_speed_recent() -> bool {
    AGENT_SPEED
        .lock()
        .ok()
        .and_then(|slot| *slot)
        .is_some_and(|at| at.elapsed() < AGENT_SPEED_WINDOW)
}

/// The open omissions that are new: the count differs from the one seen at the rule's last
/// read, or the game's inputs moved since (`State::inputs_epoch`, plan_run.rs). A row that
/// stays open with nothing changed (a standing alert no lane acts on, such as film179's
/// decisions and naval-headquarters rows, open 973 days) was judged already: the player had its
/// wake once (#584), and it is no work the executor will do at a lower speed.
/// Remembers `spdw:omit_n` and `spdw:omit_epoch`.
fn fresh_omissions(state: &mut State, open: usize) -> usize {
    let epoch = state.inputs_epoch as GameHour;
    let seen = state.done.get("spdw:omit_n").copied() == Some(open as GameHour)
        && state.done.get("spdw:omit_epoch").copied() == Some(epoch);
    state.done.insert("spdw:omit_n".into(), open as GameHour);
    state.done.insert("spdw:omit_epoch".into(), epoch);
    if seen {
        0
    } else {
        open
    }
}

/// What the rule does now; pure.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Decision {
    /// Nothing (the speed is what the phase wants, the game is paused, or a human chose).
    Keep,
    /// The game already runs at the phase's speed: remember it as the rule's.
    Holds,
    /// Set this internal speed (0-4).
    Set(i64),
    /// A human changed the speed this phase: tell the player once.
    Human,
}

/// `set` is the rule's speed in this phase (None: not yet), `human` whether a human's change
/// was noted, `before` the reading before this one (internal speed, running); pure.
pub(super) fn decide(
    current: i64,
    paused: bool,
    want_internal: i64,
    set: Option<i64>,
    human: bool,
    before: Option<(i64, bool)>,
) -> Decision {
    if paused || human {
        return Decision::Keep;
    }
    match set {
        None if current == want_internal => Decision::Holds,
        None => Decision::Set(want_internal),
        Some(s) if s == current => Decision::Keep,
        // changed while the game ran at the rule's speed: a human chose it
        Some(s) if before == Some((s, true)) => Decision::Human,
        // changed across a pause or before the rule saw it run (a launcher's unpause, its
        // start speed): the rule's speed again
        Some(s) => Decision::Set(s),
    }
}

fn phase_set(state: &State) -> Option<i64> {
    state
        .done
        .keys()
        .find_map(|k| k.strip_prefix("spd:set:").and_then(|v| v.parse().ok()))
}

fn last_read(state: &State) -> Option<(i64, bool)> {
    state.done.keys().find_map(|k| {
        let (speed, running) = k.strip_prefix("spd:last:")?.split_once(':')?;
        Some((speed.parse().ok()?, running == "1"))
    })
}

/// The fast lane: at most one `hoi4_time` a phase (and again after a launcher's unpause).
pub(super) fn step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if strings(&plan["manage"], "off").iter().any(|r| r == RULE)
        || plan["speed"] == json!(false)
        || state.skipped(now, "spd", "x")
    {
        return Ok(None);
    }
    state.skip(now, "spd", "x", READ_HOURS);
    let Ok(overview) = tools.call("hoi4_overview", &json!({})) else {
        return Ok(None);
    };
    let (Some(current), paused) = (
        overview["speed"].as_i64(),
        overview["paused"].as_bool().unwrap_or(false),
    ) else {
        return Ok(None);
    };
    let Ok(wars) = tools.call("hoi4_wars", &json!({})) else {
        return Ok(None);
    };
    let stats = tools.call("hoi4_war_stats", &json!({})).ok();
    let reason = war_reason(state, plan, &wars, stats.as_ref(), now);
    let war = reason.is_some();
    // heavy work (speed 3) or only minor work (4), an empty stretch (5); a run's start counts as
    // heavy work and as an action until seen quiet
    let open = state.sched.omissions;
    let fresh = fresh_omissions(state, open);
    if state.round.heavy_days.is_empty() {
        for back in 0..HEAVY_DAYS as GameHour {
            state.round.heavy_days.push(now / 24 - back);
        }
    }
    let acted_at = *state.round.acted_at.get_or_insert(now);
    let preparing = super::plan_operation::preparing(state);
    let window: Vec<GameHour> = state
        .round
        .heavy_days
        .iter()
        .copied()
        .filter(|d| now / 24 - d < HEAVY_WINDOW / 24)
        .collect();
    let heavy_sustained = preparing || window.len() >= HEAVY_DAYS;
    // a human in the game (multiplayer, a human host, or a speed a human chose in this run):
    // only the human may choose speed 5. The executor is alone only when the plan says so
    // (`speed.alone`, set by an unattended harness) and no human's speed change was seen.
    let alone =
        plan["speed"]["alone"] == json!(true) && !state.done.contains_key("spdw:human_seen");
    let empty =
        !war && !heavy_sustained && now.saturating_sub(acted_at) >= EMPTY_QUIET && fresh == 0;
    let now_phase: Option<&str> = ["war", "peace", "wait", "far"]
        .into_iter()
        .find(|p| state.done.contains_key(&format!("spd:phase:{p}")));
    let far_at = state.done.get("spd:phase:far").copied();
    let heavy_since_far =
        far_at.is_some_and(|at| state.round.heavy_days.last().is_some_and(|d| *d >= at / 24));
    let due_in = if (empty && alone) || far_at.is_some() {
        next_due(state, tools, plan, now)
    } else {
        None
    };
    let year = now / 24 / 365 - 5000;
    let year_key = format!("spdw:year:{year}");
    let spent = state.done.get(&year_key).copied().unwrap_or(0);
    let real = real_secs();
    learn_day(state, current + 1, !paused, now, real_ms());
    let light = light_at(state, 4, now, LOAD_WINDOW);
    let dwell_over = state
        .done
        .get("spdw:changed")
        .is_none_or(|at| now.saturating_sub(*at) >= DWELL_GAME)
        && state
            .done
            .get("spdw:changed_real")
            .is_none_or(|at| real.saturating_sub(*at) >= DWELL_REAL);
    let calm = Calm {
        heavy_sustained,
        light,
        far_ok: alone
            && empty
            && light_at(state, 5, now, FAR_LOAD_WINDOW)
            && due_in.is_some_and(|d| d > FAR_ENTER),
        far_exit: heavy_since_far
            || heavy_sustained
            || fresh > 0
            || due_in.is_none_or(|d| d <= FAR_LEAVE),
        may_change: dwell_over && spent < YEAR_BUDGET,
        dwell_over,
    };
    let phase = next_phase(now_phase, war, calm);
    if now_phase != Some(phase) {
        state.done.retain(|k, _| !k.starts_with("spd:"));
        state.done.insert(format!("spd:phase:{phase}"), now);
        if now_phase.is_some() {
            state.done.insert("spdw:changed".into(), now);
            state.done.insert("spdw:changed_real".into(), real);
            // a change outside a war's start or end counts against the year's budget
            if phase != "war" && now_phase != Some("war") {
                *state.done.entry(year_key).or_insert(0) += 1;
            }
        }
    }
    let game = wanted(plan, phase);
    let want = game - 1;
    let set = phase_set(state);
    let human = state.done.contains_key("spd:human");
    let before = last_read(state);
    state.done.retain(|k, _| !k.starts_with("spd:last:"));
    state.done.insert(
        format!("spd:last:{current}:{}", if paused { 0 } else { 1 }),
        now,
    );
    let against = match (&reason, phase) {
        (Some(r), _) => format!(" while it manages a war ({r})"),
        (None, "far") => format!(
            " in a long empty stretch (no heavy work, no lane acted for 2 days, no new omission; the next thing to act on in {} days)",
            due_in.unwrap_or(0) / 24
        ),
        (None, "wait") => " with only minor work due (picks, power, decisions)".to_string(),
        (None, _) => format!(
            " with heavy peace work under way (production, construction, armies, templates, air, an operation preparing){}",
            if fresh > 0 {
                format!("; {fresh} new omission(s)")
            } else {
                String::new()
            }
        ),
    };
    let mut decision = decide(current, paused, want, set, human, before);
    // the run's own player set this speed through the server (an unpause at its brief's speed):
    // an agent of the system, not a human at the keyboard; the rule's speed again (t1939m,
    // 24 Nov 2026: the player unpaused at game speed 3 on 30 August, the rule took it for a
    // human's choice and kept speed 3 through the declaration it wanted at speed 2)
    if decision == Decision::Human && agent_speed_recent() {
        decision = Decision::Set(set.unwrap_or(want));
    }
    match decision {
        Decision::Keep => Ok(None),
        Decision::Holds => {
            state.done.insert(format!("spd:set:{current}"), now);
            Ok(None)
        }
        Decision::Human => {
            state.done.insert("spd:human".into(), now);
            state.done.insert("spdw:human_seen".into(), now);
            let message = format!(
                "the game runs at speed {} (set by a human); the agent prefers speed {game}{against}: at war an order and its read-back cost about a game day each at speed 3, heavy peace work speed 3, minor picks speed 4, a long empty stretch speed 5. It keeps the human's speed for this {phase} and does not change it again",
                current + 1
            );
            super::plan_manage::tell_player(state, plan, now, RULE, "speed:human", message);
            Ok(None)
        }
        Decision::Set(speed) => {
            let (ok, why) = state.act(tools, lease, "hoi4_time", json!({"speed": speed}), "spd")?;
            // the rule's own order is not a lane's work
            state.round.took_seen = state.round.took;
            state.done.retain(|k, _| !k.starts_with("spd:set:"));
            // a refused change is not re-sent on a beat: the game's speed counts as the rule's
            state
                .done
                .insert(format!("spd:set:{}", if ok { speed } else { current }), now);
            if ok {
                state.done.retain(|k, _| !k.starts_with("spd:last:"));
                state.done.insert(format!("spd:last:{speed}:1"), now);
            }
            let line = format!(
                "speed {} -> {}{against}: {ok} {why}",
                current + 1,
                speed + 1
            );
            super::plan_manage::note(state, RULE, line.clone());
            Ok(Some(line))
        }
    }
}

// (the test clock sits here, after the rule's code: scripts/hoi4facts/plan_keys.py reads the
// code above the first test attribute)
#[cfg(test)]
thread_local! {
    static REAL: std::cell::Cell<i64> = const { std::cell::Cell::new(1_000_000) };
}
#[cfg(test)]
fn real_secs() -> i64 {
    REAL.with(|r| r.get())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// t1939l (24 Nov 2026): from three days before a dated declaration until it is out, the
    /// opening is war work.
    #[test]
    fn a_dated_declaration_is_war_work_from_three_days_before() {
        let plan = json!({"diplomacy": [
            {"action": "declare", "target": "POL", "when": "date >= 1939.9.1"},
            {"action": "declare", "target": "HOL", "when": {"all": ["date >= 1940.5.10", "capitulated:POL"]}},
            {"action": "guarantee", "target": "HUN", "when": "date >= 1939.8.20"}]});
        let day = super::super::date_hour("1939.9.1").unwrap();
        assert_eq!(dated_declaration_near(&plan, &[], day - 4 * 24), None);
        assert_eq!(
            dated_declaration_near(&plan, &[], day - 2 * 24).as_deref(),
            Some("POL")
        );
        assert_eq!(
            dated_declaration_near(&plan, &[], day + 8 * 24).as_deref(),
            Some("POL")
        );
        assert_eq!(
            dated_declaration_near(&plan, &["POL".into()], day + 8 * 24),
            None
        );
        let may = super::super::date_hour("1940.5.10").unwrap();
        assert_eq!(
            dated_declaration_near(&plan, &["POL".into()], may - 24).as_deref(),
            Some("HOL")
        );
    }

    fn wars(enemies: &[&str], borders: &[&str]) -> Value {
        json!({"wars": {"enemies": enemies, "wars_won": []},
            "borders": borders.iter().map(|t| json!({"neighbour_tag": t, "hostile": true})).collect::<Vec<_>>(),
            "occupied_own_states": []})
    }

    fn stats(own: f64) -> Value {
        json!({"player": {"tag": "GER"}, "wars": [{"includes_player": true, "relations": [
            {"countries": [{"tag": "GER", "casualties": own}, {"tag": "FRA", "casualties": 10.0}]}]}]})
    }

    const DAY: GameHour = 24;

    #[test]
    fn the_phoney_war_is_peace_an_executing_operation_or_an_attack_is_war() {
        let plan = json!({"operations": [{"id": "op_low", "enemies": ["HOL", "BEL"]},
                                         {"id": "op_fra", "enemies": ["FRA"]}]});
        let mut st = State::default();
        // Germany borders France at war since 1939, nothing happens: peace for this rule
        let phoney = wars(&["FRA", "ENG", "POL"], &["FRA", "HOL"]);
        let t0 = 1000;
        assert_eq!(
            war_reason(&mut st, &plan, &phoney, Some(&stats(500.0)), t0),
            None
        );
        assert_eq!(
            war_reason(&mut st, &plan, &phoney, Some(&stats(500.0)), t0 + DAY),
            None
        );
        // Holland declared on: war at once (before the operation executes)
        let hol = wars(&["FRA", "ENG", "HOL"], &["FRA", "HOL"]);
        let r = war_reason(&mut st, &plan, &hol, Some(&stats(500.0)), t0 + 2 * DAY).unwrap();
        assert!(r.contains("HOL"), "{r}");
        // the operation executes until it ends, even past the week
        st.done.insert("op:op_low:exec".into(), t0 + 3 * DAY);
        let r = war_reason(&mut st, &plan, &hol, Some(&stats(500.0)), t0 + 12 * DAY).unwrap();
        assert!(r.contains("op_low executes"), "{r}");
        st.done.insert("op:op_low:end".into(), t0 + 20 * DAY);
        assert_eq!(executing_operations(&st), Vec::<String>::new());
        // ended, the French border quiet: peace again (France was never seen at peace)
        assert_eq!(
            war_reason(&mut st, &plan, &hol, Some(&stats(500.0)), t0 + 21 * DAY),
            None
        );
        // France attacks: own losses rise, war for a week after the last loss
        assert!(war_reason(&mut st, &plan, &hol, Some(&stats(900.0)), t0 + 22 * DAY).is_some());
        assert!(war_reason(&mut st, &plan, &hol, Some(&stats(900.0)), t0 + 28 * DAY).is_some());
        assert_eq!(
            war_reason(&mut st, &plan, &hol, Some(&stats(900.0)), t0 + 30 * DAY),
            None
        );
        // an own state lost: war
        let mut lost = hol.clone();
        lost["occupied_own_states"] = json!([{"state_id": 42, "controller": "FRA"}]);
        assert!(war_reason(&mut st, &plan, &lost, None, t0 + 31 * DAY).is_some());
        // still held a week later with nothing new: the attack is old news
        assert_eq!(war_reason(&mut st, &plan, &lost, None, t0 + 39 * DAY), None);
    }

    use std::cell::RefCell;
    use std::collections::HashMap;

    struct Game {
        replies: RefCell<HashMap<&'static str, Value>>,
        sent: RefCell<Vec<Value>>,
    }
    impl Game {
        fn new(speed: i64, paused: bool, wars: Value) -> Game {
            Game {
                replies: RefCell::new(
                    [
                        ("hoi4_overview", json!({"speed": speed, "paused": paused})),
                        ("hoi4_wars", wars),
                    ]
                    .into_iter()
                    .collect(),
                ),
                sent: RefCell::new(Vec::new()),
            }
        }
        fn screen(&self, speed: i64, paused: bool) {
            self.replies
                .borrow_mut()
                .insert("hoi4_overview", json!({"speed": speed, "paused": paused}));
        }
    }
    impl Tools for Game {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if args.get("request_id").is_some() {
                self.sent.borrow_mut().push(args.clone());
                if let Some(s) = args["speed"].as_i64() {
                    self.replies.borrow_mut().get_mut("hoi4_overview").unwrap()["speed"] = json!(s);
                }
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            Ok(self
                .replies
                .borrow()
                .get(name)
                .cloned()
                .unwrap_or_else(|| json!({})))
        }
    }

    #[test]
    fn a_phoney_war_runs_at_three_and_the_launchers_unpause_is_not_a_human() {
        // w46c1: the bed starts paused at the tool's speed 2 (the game's 3) with France at war
        let plan = json!({"operations": [{"id": "op_low", "enemies": ["HOL"]}]});
        let tools = Game::new(2, true, wars(&["FRA", "POL"], &["FRA", "HOL"]));
        let mut st = State::default();
        assert!(step(&mut st, &tools, &plan, "l", 1000).unwrap().is_none());
        // the launcher unpauses at the game's speed 4 (internal 3): the peace speed 3 is set
        tools.screen(3, false);
        let out = step(&mut st, &tools, &plan, "l", 1006).unwrap().unwrap();
        assert!(out.contains("speed 4 -> 3 with heavy peace work"), "{out}");
        // the harness pauses and unpauses at the game's speed 2: not a human, set again
        tools.screen(1, true);
        assert!(step(&mut st, &tools, &plan, "l", 1012).unwrap().is_none());
        tools.screen(1, false);
        assert!(step(&mut st, &tools, &plan, "l", 1018).unwrap().is_some());
        assert!(!st.done.contains_key("spd:human"));
        assert_eq!(tools.sent.borrow().len(), 2);
        // Holland declared on: the game's speed 2
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_wars", wars(&["FRA", "POL", "HOL"], &["FRA", "HOL"]));
        let out = step(&mut st, &tools, &plan, "l", 1024).unwrap().unwrap();
        assert!(out.contains("speed 3 -> 2") && out.contains("HOL"), "{out}");
    }

    #[test]
    fn a_humans_change_while_running_is_kept_for_the_phase() {
        let plan = json!({"operations": [{"id": "op_low", "enemies": ["POL"]}]});
        let tools = Game::new(2, false, wars(&[], &["POL"]));
        let mut st = State::default();
        // peace at the game's speed 3: nothing sent, remembered as the rule's
        assert!(step(&mut st, &tools, &plan, "l", 1000).unwrap().is_none());
        // war with Poland: the game's speed 2 (internal 1)
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_wars", wars(&["POL"], &["POL"]));
        let out = step(&mut st, &tools, &plan, "l", 1006).unwrap().unwrap();
        assert!(out.contains("speed 3 -> 2"), "{out}");
        assert_eq!(tools.sent.borrow()[0]["speed"], json!(1));
        // a human raises it to 3 while it runs: one note, never set again in this war
        tools.screen(2, false);
        assert!(step(&mut st, &tools, &plan, "l", 1012).unwrap().is_none());
        assert!(st.done.contains_key("spd:human"));
        assert!(step(&mut st, &tools, &plan, "l", 1018).unwrap().is_none());
        assert_eq!(
            tools.sent.borrow().len(),
            1,
            "no retry after a human's change"
        );
        // the switch
        let off = json!({"manage": {"off": ["speed"]}});
        let mut fresh = State::default();
        assert!(step(&mut fresh, &tools, &off, "l", 1000).unwrap().is_none());
    }

    #[test]
    fn peace_three_war_two_wait_four_never_five() {
        assert_eq!(wanted(&json!({}), "peace"), 3);
        assert_eq!(wanted(&json!({}), "war"), 2);
        assert_eq!(wanted(&json!({}), "wait"), 4);
        assert_eq!(wanted(&json!({"speed": {"peace": 5}}), "peace"), 3);
        assert_eq!(wanted(&json!({"speed": {"wait": 5}}), "wait"), 4);
    }

    fn calm(heavy_sustained: bool, far_ok: bool, far_exit: bool, may_change: bool) -> Calm {
        Calm {
            heavy_sustained,
            far_ok,
            far_exit,
            may_change,
            dwell_over: may_change,
            light: true,
        }
    }

    #[test]
    fn the_phase_by_the_weight_of_the_work_with_dwell_and_war_at_once() {
        // first phase: heavy work under way 3, otherwise 4, an empty stretch 5
        assert_eq!(
            next_phase(None, false, calm(true, false, true, true)),
            "peace"
        );
        assert_eq!(
            next_phase(None, false, calm(false, false, true, true)),
            "wait"
        );
        assert_eq!(
            next_phase(None, false, calm(false, true, false, true)),
            "far"
        );
        // a war: 2 at once from any phase, dwell or not
        for p in ["peace", "wait", "far"] {
            assert_eq!(
                next_phase(Some(p), true, calm(false, false, false, false)),
                "war"
            );
        }
        // stepping up waits out the dwell
        assert_eq!(
            next_phase(Some("peace"), false, calm(false, false, true, false)),
            "peace"
        );
        assert_eq!(
            next_phase(Some("peace"), false, calm(false, false, true, true)),
            "wait"
        );
        // heavy work under way keeps 3; sustained heavy work takes 3 from 4 after the dwell
        assert_eq!(
            next_phase(Some("peace"), false, calm(true, false, true, true)),
            "peace"
        );
        assert_eq!(
            next_phase(Some("wait"), false, calm(true, false, true, false)),
            "wait"
        );
        assert_eq!(
            next_phase(Some("wait"), false, calm(true, false, true, true)),
            "peace"
        );
        // 5 only when allowed, left at once before the next due thing
        assert_eq!(
            next_phase(Some("wait"), false, calm(false, true, false, true)),
            "far"
        );
        assert_eq!(
            next_phase(Some("far"), false, calm(false, false, true, false)),
            "wait"
        );
        assert_eq!(
            next_phase(Some("far"), false, calm(true, false, true, false)),
            "peace"
        );
        assert_eq!(wanted(&json!({}), "far"), 5);
    }

    /// A game without a war, with two research slots and a focus running.
    fn calm_game() -> Game {
        let tools = Game::new(2, false, wars(&[], &["HOL"]));
        tools.replies.borrow_mut().insert(
            "hoi4_research",
            json!({"slots": [{"researching": "a"}, {"researching": "b"}]}),
        );
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_focus_completed", json!({"active_key": "f1"}));
        tools
    }

    /// Lane `lane` acted at `at` with an order the game took.
    fn did(st: &mut State, lane: &str, at: GameHour) {
        st.round.took += 1;
        st.round.lane_acted(lane, at);
    }

    fn set_real(secs: i64) {
        REAL.with(|r| r.set(secs));
    }

    #[test]
    fn no_four_three_four_on_alternating_minor_and_heavy_days() {
        const DAY: GameHour = 24;
        let plan = json!({"operations": [{"id": "op_low", "enemies": ["HOL"]}]});
        let tools = calm_game();
        let mut st = State::default();
        let t0 = 1000 * 365 * DAY;
        set_real(0);
        // the run's start counts as heavy work: 3
        assert!(step(&mut st, &tools, &plan, "l", t0).unwrap().is_none());
        // heavy work every other day for 60 days: 3 throughout, nothing sent
        let mut changes = 0;
        for day in 1..60 {
            set_real(day * 100);
            if day % 2 == 0 {
                did(&mut st, "construction", t0 + day * DAY);
            } else {
                did(&mut st, "research", t0 + day * DAY);
            }
            if step(&mut st, &tools, &plan, "l", t0 + day * DAY)
                .unwrap()
                .is_some()
            {
                changes += 1;
            }
        }
        assert_eq!(changes, 0);
        // only minor work for two weeks: 4, once
        for day in 60..80 {
            set_real(day * 100);
            did(&mut st, "focus", t0 + day * DAY);
            if let Some(out) = step(&mut st, &tools, &plan, "l", t0 + day * DAY).unwrap() {
                assert!(out.contains("speed 3 -> 4"), "{out}");
                changes += 1;
            }
        }
        assert_eq!(changes, 1);
        // one heavy task inside the quiet stretch: done at 4
        set_real(8100);
        did(&mut st, "production", t0 + 81 * DAY);
        assert!(step(&mut st, &tools, &plan, "l", t0 + 81 * DAY)
            .unwrap()
            .is_none());
        // the real-time dwell: game weeks passed but 10 real seconds: heavy days do not change it
        for day in [82, 83, 84] {
            did(&mut st, "templates", t0 + day * DAY);
        }
        set_real(7900 + 10);
        st.done.insert("spdw:changed_real".into(), 7900);
        assert!(step(&mut st, &tools, &plan, "l", t0 + 96 * DAY)
            .unwrap()
            .is_none());
        // a war: 2 at once
        tools
            .replies
            .borrow_mut()
            .insert("hoi4_wars", wars(&["HOL"], &["HOL"]));
        let out = step(&mut st, &tools, &plan, "l", t0 + 96 * DAY + 6)
            .unwrap()
            .unwrap();
        assert!(out.contains("-> 2"), "{out}");
    }

    #[test]
    fn refused_orders_and_turns_that_sent_nothing_do_not_hold_speed_three() {
        // film179 (1936.01-1938.09, peace): a trade or design turn every few days whose orders
        // the game refused (trade_set 65 NotApplied) or that sent none (a held order's note, a
        // given-up issue), minor picks taken between: the old rule held 3 for 84% of the run
        const DAY: GameHour = 24;
        let plan = json!({});
        let tools = calm_game();
        let mut st = State::default();
        let t0 = 1000 * 365 * DAY;
        set_real(0);
        // the run's start is heavy work: 3
        assert!(step(&mut st, &tools, &plan, "l", t0).unwrap().is_none());
        assert!(st.done.contains_key("spd:phase:peace"));
        let mut outs = Vec::new();
        for day in 1..120 {
            set_real(day * 100);
            let at = t0 + day * DAY;
            match day % 4 {
                // a heavy lane's turn: its orders all refused
                0 => st.round.lane_acted("trade", at),
                // a heavy lane's turn that sent nothing ("not sent unchanged", "not started yet")
                1 => st.round.lane_acted("designs", at),
                // a minor pick the game took
                2 => did(&mut st, "research", at),
                _ => {}
            }
            if let Some(out) = step(&mut st, &tools, &plan, "l", at).unwrap() {
                outs.push(out);
            }
        }
        assert_eq!(outs.len(), 1, "{outs:?}");
        assert!(outs[0].contains("speed 3 -> 4"), "{outs:?}");
        // the same turns with orders the game took: heavy work under way, 3 holds
        let mut busy = State::default();
        set_real(0);
        step(&mut busy, &tools, &plan, "l", t0).unwrap();
        for day in 1..120 {
            set_real(day * 100);
            let at = t0 + day * DAY;
            if day % 4 == 0 {
                did(&mut busy, "trade", at);
            }
            assert!(step(&mut busy, &tools, &plan, "l", at).unwrap().is_none());
        }
        assert!(busy.done.contains_key("spd:phase:peace"));
    }

    #[test]
    fn a_standing_omission_does_not_hold_the_speed_down_a_new_one_does() {
        // film179: the decisions and naval-headquarters rows stayed open 973 days, no lane acting
        // on them; speed 5 waited for "no open omission" all run
        const DAY: GameHour = 24;
        let alone = json!({"speed": {"alone": true}});
        let tools = calm_game();
        let mut st = State::default();
        st.done.insert("spdr:obs".into(), 100 * DAY);
        st.done.insert("spdf:obs".into(), 120 * DAY);
        st.sched.omissions = 2;
        let t0 = 1000 * 365 * DAY;
        set_real(0);
        step(&mut st, &tools, &alone, "l", t0).unwrap();
        // fifteen quiet days later the same two rows, nothing changed: 5
        set_real(10_000);
        let out = step(&mut st, &tools, &alone, "l", t0 + 15 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 3 -> 5"), "{out}");
        // the rows unchanged: 5 holds
        assert!(step(&mut st, &tools, &alone, "l", t0 + 16 * DAY)
            .unwrap()
            .is_none());
        // the game's inputs moved (an alert lit): the open rows are new work, 4 at once
        st.inputs_changed();
        let out = step(&mut st, &tools, &alone, "l", t0 + 17 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 5 -> 4"), "{out}");
    }

    #[test]
    fn speed_five_holds_for_the_dwell_before_the_next_due_thing() {
        // the next pick 20 days off: too close for 5 (it would have to step down within the
        // dwell); 4 does it. 40 days off: 5, down to 4 ten days before.
        const DAY: GameHour = 24;
        let alone = json!({"speed": {"alone": true}});
        let t0 = 1000 * 365 * DAY;
        for (obs, five) in [(20 * DAY, false), (40 * DAY, true)] {
            let tools = calm_game();
            let mut st = State::default();
            st.done.insert("spdr:obs".into(), obs);
            st.done.insert("spdf:obs".into(), obs);
            set_real(0);
            step(&mut st, &tools, &alone, "l", t0).unwrap();
            set_real(10_000);
            let out = step(&mut st, &tools, &alone, "l", t0 + 15 * DAY)
                .unwrap()
                .unwrap();
            // first seen on day 15: due in `obs`
            assert_eq!(out.contains("-> 5"), five, "{obs}: {out}");
            assert_eq!(out.contains("-> 4"), !five, "{obs}: {out}");
        }
    }

    #[test]
    fn speed_five_only_alone_rare_and_left_before_the_next_due_thing() {
        const DAY: GameHour = 24;
        let t0 = 1000 * 365 * DAY;
        let run = |plan: &Value| {
            let tools = calm_game();
            let mut st = State::default();
            st.done.insert("spdr:obs".into(), 100 * DAY);
            st.done.insert("spdf:obs".into(), 120 * DAY);
            set_real(0);
            step(&mut st, &tools, plan, "l", t0).unwrap();
            set_real(10_000);
            let out = step(&mut st, &tools, plan, "l", t0 + 15 * DAY).unwrap();
            (st, tools, out)
        };
        // a human may be present (no `speed.alone`): 4, never 5
        let (_, _, out) = run(&json!({}));
        assert!(out.unwrap().contains("speed 3 -> 4"));
        // alone: 5 in the long empty stretch
        let alone = json!({"speed": {"alone": true}});
        let (mut st, tools, out) = run(&alone);
        let out = out.unwrap();
        assert!(
            out.contains("speed 3 -> 5") && out.contains("empty"),
            "{out}"
        );
        // ten days before the research completes (first seen on day 15, 100 days): 4 at once
        let out = step(&mut st, &tools, &alone, "l", t0 + 106 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 5 -> 4"), "{out}");
        // a human's change seen: never 5 again in this run
        st.done.insert("spdw:human_seen".into(), t0);
        assert!(!st.done.contains_key("spd:phase:far"));
    }

    #[test]
    fn a_light_load_runs_faster_a_heavy_load_stays_at_three_even_with_only_minor_work() {
        const DAY: GameHour = 24;
        let alone = json!({"speed": {"alone": true}});
        let t0 = 1000 * 365 * DAY;
        // LIGHT: a few one-second picks a month (a small or isolated country)
        let tools = calm_game();
        let mut light = State::default();
        light.done.insert("spdr:obs".into(), 100 * DAY);
        light.done.insert("spdf:obs".into(), 120 * DAY);
        light.round.cost(t0 - 40 * DAY, 0.02);
        set_real(0);
        step(&mut light, &tools, &alone, "l", t0).unwrap();
        set_real(10_000);
        let out = step(&mut light, &tools, &alone, "l", t0 + 15 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("-> 5"), "{out}");
        // HEAVY: a built-up country, only minor picks but six 3-second actions a game day
        let mut busy = State::default();
        for h in 0..(15 * DAY) {
            if h % 4 == 0 {
                busy.round.cost(t0 + h, 3.0);
                did(&mut busy, "research", t0 + h);
            }
        }
        set_real(0);
        step(&mut busy, &tools, &alone, "l", t0).unwrap();
        set_real(10_000);
        assert!(step(&mut busy, &tools, &alone, "l", t0 + 15 * DAY)
            .unwrap()
            .is_none());
        assert!(busy.done.contains_key("spd:phase:peace"));
    }

    #[test]
    fn a_game_day_is_measured_at_the_speed_it_ran() {
        let mut st = State::default();
        learn_day(&mut st, 4, true, 1000, 0);
        learn_day(&mut st, 4, true, 1024, 1200);
        assert_eq!(day_ms(&st, 4) as i64, 1200);
        // a pause between reads teaches nothing
        learn_day(&mut st, 4, false, 1048, 9000);
        learn_day(&mut st, 4, true, 1072, 99_000);
        assert_eq!(day_ms(&st, 4) as i64, 1200);
    }

    #[test]
    fn the_years_budget_stops_further_changes() {
        const DAY: GameHour = 24;
        let plan = json!({});
        let tools = calm_game();
        let mut st = State::default();
        let t0 = 1000 * 365 * DAY;
        set_real(0);
        step(&mut st, &tools, &plan, "l", t0).unwrap();
        let year = t0 / 24 / 365 - 5000;
        st.done.insert(format!("spdw:year:{year}"), YEAR_BUDGET);
        set_real(100_000);
        // the heavy work of the run's start is over: 3 steps up to 4 even with the budget spent
        // (a spent budget never holds 3 after the work ended)
        let out = step(&mut st, &tools, &plan, "l", t0 + 30 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 3 -> 4"), "{out}");
        // sustained heavy work at 4 with the budget spent: 4 holds
        set_real(200_000);
        for day in 40..47 {
            did(&mut st, "construction", t0 + day * DAY);
        }
        assert!(step(&mut st, &tools, &plan, "l", t0 + 47 * DAY)
            .unwrap()
            .is_none());
        assert!(st.done.contains_key("spd:phase:wait"));
    }

    #[test]
    fn the_phase_speed_is_set_and_only_a_change_while_running_is_a_humans() {
        // the phase's speed already runs: remembered
        assert_eq!(decide(2, false, 2, None, false, None), Decision::Holds);
        // war starts: speed 2 (internal 1)
        assert_eq!(decide(2, false, 1, None, false, None), Decision::Set(1));
        // paused: waits, the speed stays due
        assert_eq!(decide(2, true, 1, None, false, None), Decision::Keep);
        // it holds
        assert_eq!(
            decide(1, false, 1, Some(1), false, Some((1, true))),
            Decision::Keep
        );
        // changed while it ran at the rule's speed: a human
        assert_eq!(
            decide(2, false, 1, Some(1), false, Some((1, true))),
            Decision::Human
        );
        assert_eq!(
            decide(2, false, 1, Some(1), true, Some((2, true))),
            Decision::Keep
        );
        // changed across a pause: the launcher's unpause, set again
        assert_eq!(
            decide(2, false, 1, Some(1), false, Some((1, false))),
            Decision::Set(1)
        );
    }
}
