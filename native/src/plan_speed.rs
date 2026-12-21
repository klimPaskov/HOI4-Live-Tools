//! Game speed by the war the country manages (rule `speed`, manage.off "speed"; plan key
//! `speed` {"peace": 3, "war": 2} in the game's own speeds 1-5, defaults 3 and 2).
//!
//! while the country only builds its economy and army, the game's speed 3
//! is the default; while it has a war to manage, speed 2. Value judgement: at war an order and
//! its read-back cost about a game day each at speed 3, and the war's orders are the ones whose
//! timing decides battles; in peace the same delay costs nothing that compounds. In multiplayer
//! the human sets the pace: the rule sets the speed only when the phase changes (a war to manage
//! begins or ends), remembers what it set, and when a human changes the speed inside the phase
//! (higher or lower) it never sets it again for that phase: it tells the player once (a note in
//! the run result's `manage.speed` and a `wake_player` alarm; the server has no in-game chat
//! tool) and plays on. It never pauses or unpauses.
//!
//! Four levels by the WEIGHT of what is due ("Sometimes the agent should
//! bump it to 4 speed as well"; "4 speed is not only when there is nothing to do, but only like
//! minor actions, like choosing a focus, choosin a research, spending pp, etc"; "speed 5 is fine
//! too for long empty stretches"):
//!   2  a war is managed (below);
//!   3  HEAVY peace work under way (plan_run.rs HEAVY_GAME_DAYS, weighed per action by the
//!      executor's own measured time: work that cannot be done in time at speed 4, its taken
//!      orders kept the executor for three game days of speed 4; a window job such as the
//!      designer, a disband, an operation started; an operation preparing): heavy
//!      actions on HEAVY_DAYS distinct days of the last HEAVY_WINDOW, or an operation preparing.
//!      Only work that took effect counts: a lane turn whose every order the game refused did
//!      nothing (plan_run.rs `Round::worked`). A lone heavy order is done at 4;
//!   4  the normal speed while only MINOR one-click actions come due (a focus, a research, a law
//!      or advisor, a decision, an officer-corps or doctrine pick, an event, a design-company
//!      trait): the executor does them at 4 on their day;
//!   5  a stretch without heavy work, only when no human is in the game: no heavy order taken
//!      for EMPTY_QUIET and none under way, no NEW omission (a standing one that no lane acts on
//!      is the player's, not the executor's work). MINOR picks run through it
//! (     "yes, speed 5 can run through minor picks"), and only when the heavy work's rhythm
//!      lets it hold for the dwell (RHYTHM): a focus, a research, power spent, a
//!      decision, an adviser are done at 5. It ends at once for heavy work taken, a new
//!      omission, a war or an attack (a dated declaration is war work DECLARE_LEAD ahead, an
//!      operation preparing is heavy work), or a human seen. The plan's other dates are not
//!      read: most are deadlines and notes (film179's plan: 367 dates), and a dated heavy row
//!      ends 5 by its first order.
//!
//! SPEED-1: 1936.01-1938.09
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
//! peace for this rule: the speed of building the economy and the army. (w46c1:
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
/// The game hour of the last tick that ended at its budget with due rows not reached (plan_run.rs
/// `run`): heavy work for this rule for a game day.
pub(super) const DUE_CUT: &str = "spdw:due_cut";
/// How often the phase is read (game hours): a declaration is seen within a quarter of a day.
const READ_HOURS: GameHour = 6;
/// A loss, an own state lost or a planned war declared counts this long (a game week).
const QUIET: GameHour = 7 * 24;
/// STABILITY ("make sure that it wouldn't be constant switching of speed, i
/// don't want it to go from 4 then to 3 every few seconds. It still has to be somewhat stable"):
/// a speed, once set, holds at least DWELL_GAME of game time and DWELL_REAL of real time; only a
/// war (declared by us or on us, an operation executing), an attack or heavy work arriving steps
/// down at once (the owner's stability, is a chosen speed held for a
/// real stretch, not a count of changes; the yearly budget of six changes it replaced spent 1937
/// by 28 April in the film179 replay and locked a quiet half-year out of speed 5, and released
/// one-day spells at 5 on each 1 January, ended on 2 January by the year's first production
/// rework).
const DWELL_GAME: GameHour = 14 * 24;
/// The real-time half of the dwell (seconds).
const DWELL_REAL: i64 = 90;
/// Heavy work looked at over this window: speed 3 stays while any heavy action fell inside it
/// (no 4-3-4 over a stretch of recurring heavy work)...
const HEAVY_WINDOW: GameHour = 14 * 24;
/// ...and speed 4 steps down to 3 only for heavy work on at least this many distinct days of the
/// window (a single short heavy task is done at 4).
const HEAVY_DAYS: usize = 3;
/// Speed 5 needs this long without work heavy at 5 taken (minor picks do not count).
const EMPTY_QUIET: GameHour = 2 * 24;
/// STABILITY of speed 5: it starts only when the heavy work's own rhythm lets it hold for the
/// dwell, heavy days over the last RHYTHM no more often than one a DWELL_GAME. Otherwise the
/// next heavy order ends it within a game day or two, a second or two of real time (film179
/// replayed without it: 5-stretches of 1 to 8 days).
const RHYTHM: GameHour = 2 * DWELL_GAME;

/// MANAGEMENT LOAD ("5 speed is logical for like smaller countries or like
/// isolated countries, where there isn't much to manage. And later in the game when everything
/// is built up then it makes sense to continue with lower speeds"): the real seconds of executor
/// work per game day (every lane's actions, measured) against the real seconds a game day lasts
/// at a speed (measured by this rule's reads, these defaults until measured). A speed is light
/// enough when the work takes at most LOAD_SHARE of its day: the rest is left for the reads, the
/// player and the unexpected. No country or date in the rule: a small country has little load
/// and may run faster; a built-up one has a steady stream and stays at 3.
/// Speeds 3-5 as film179 measured them on this Mac (inproc.log: 5119, 2741 ms; speed 5 from
/// s0a/p169b: 1340 ms); 1-2 are not measured. The heavy weight (HEAVY_GAME_DAYS) reads the same
/// lengths, so before a speed has been measured its work is weighed by these.
const DAY_MS_DEFAULT: [i64; 5] = [16000, 9000, 5119, 2741, 1340];
/// The share of a game day the executor's work may take at a speed: all of it, the bound at
/// which it keeps up (its work of a game day done within that day). bu193fa (film binary)
/// : half a day held speed 3 for 81% of the build-up; the measured work (whole acted ticks,
/// every lane's reads included) was 0.3-4.3 s a game day against 3.5 s a day at 4, so at half
/// (1.7 s) 11 of 14 fortnights read "not light" while the executor kept up.
const LOAD_SHARE: f64 = 1.0;
/// The load is looked at over this window, for 4 and for 5.
const LOAD_WINDOW: GameHour = 14 * 24;

/// Real milliseconds a game day lasts at game speed `speed` (1-5): measured, else the default.
pub(super) fn day_ms(state: &State, speed: i64) -> f64 {
    state
        .done
        .get(&format!("spdw:dayms:{speed}"))
        .copied()
        .unwrap_or(DAY_MS_DEFAULT[(speed.clamp(1, 5) - 1) as usize]) as f64
}

/// The day length the heavy weight is judged by at game speed `speed` (plan_run.rs
/// HEAVY_GAME_DAYS): the measured one, kept within half and twice this Mac's film179 measure, so
/// one bad sample (a read gap while the game stalled) cannot make every action minor or heavy.
fn heavy_day_ms(state: &State, speed: i64) -> f64 {
    let base = DAY_MS_DEFAULT[(speed.clamp(1, 5) - 1) as usize] as f64;
    day_ms(state, speed).clamp(0.5 * base, 2.0 * base)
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
    // work (t1939l: the rule went 3 -> 4 "with only minor work due" eight days after
    // the Polish declaration's date while one slow step held the war's start)
    if let Some(tag) = dated_declarations(plan, &at_war, now, declare_lead(state), DECLARE_TAIL)
        .into_iter()
        .find(|tag| !held_past_its_date(state, plan, tag, now))
    {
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
    /// Speed 5 may start: alone (no human), no heavy order taken for EMPTY_QUIET and none under
    /// way, no new omission.
    pub far_ok: bool,
    /// Speed 5 must end: heavy work took effect since it began, a new omission opened, or a
    /// human was seen. Minor picks are done at 5.
    pub far_exit: bool,
    /// The chosen speed has held DWELL_GAME of game time and DWELL_REAL of real time: a faster
    /// speed may be taken (a slower one is taken at once for heavy work, a war or an attack).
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
        // heavy work arriving: 3 at once
        Some("wait") if c.heavy_sustained || !c.light => "peace",
        Some("wait") if c.far_ok && c.dwell_over => "far",
        Some("wait") => "wait",
        _ if !c.dwell_over || c.heavy_sustained || !c.light => "peace",
        _ if c.far_ok => "far",
        _ => "wait",
    }
}

/// How long before a dated declaration its opening counts as war work (game hours).
pub(super) const DECLARE_LEAD: GameHour = 3 * 24;
/// How long after its date a declaration not yet out still counts as due (game hours).
const DECLARE_TAIL: GameHour = 30 * 24;

/// The longest lead a dated declaration counts as war work: the executor's longest action of the
/// last week (the real seconds one step kept it, `Round::work_days`) as the game hours it spans
/// at speed 3, so the slower war speed is set before the step that could run past the date
/// begins; never under DECLARE_LEAD nor over DECLARE_LEAD_MAX. J2e: the rule set
/// speed 3 on 04.03 (the date 04.09 six days off), the next step ran 61 s, 11 game days at speed
/// 3, and the next tick found Denmark and Norway due on 04.15.
pub(super) fn declare_lead(state: &State) -> GameHour {
    step_span(state, 3).clamp(DECLARE_LEAD, DECLARE_LEAD_MAX)
}

/// The real seconds of the executor's longest action or whole tick of the last week.
fn longest_step_secs(state: &State) -> f64 {
    state.round.longest_step(state.last_hour, 7)
}

/// The game hours the longest recent action spans at game speed `speed` (1-5).
pub(super) fn step_span(state: &State, speed: i64) -> GameHour {
    (longest_step_secs(state) * 1000.0 / day_ms(state, speed) * 24.0).ceil() as GameHour
}

/// THE STEP'S SPAN BOUNDS THE SPEED (after J2e: one 61-second step
/// ran 04.02 to 04.14 at speed 3): every dated piece of work (a declaration, a pocket, own soil)
/// is seen once a step, so a step may span at most a game day. The highest speed at or under
/// `game` at which the longest recent step spans a game day or less, never under the plan's
/// `speed.floor` (default 2); with the reason when it lowers.
pub(super) fn span_bound(
    state: &State,
    plan: &Value,
    game: i64,
    phase: &str,
    now: GameHour,
) -> (i64, Option<String>) {
    // the wait and far phases run minor picks through 4 and 5 by design;
    // dated work is war and peace work
    if !matches!(phase, "war" | "peace") {
        return (game, None);
    }
    let recent = state.round.longest_step(now, SPAN_DAYS);
    let span = |speed: i64| (recent * 1000.0 / day_ms(state, speed) * 24.0).ceil() as GameHour;
    // AT WAR AND NEAR A DATED COMMITMENT THE FLOOR IS SPEED 1 (R-q21:
    // the floor was 2, the war's own speed, so the bound could never lower the speed it was
    // built for; J2p's ticks spanned 26-100 game hours at speed 2 through Denmark's and Norway's
    // day and no speed order was ever sent): a player lowers the speed for the few days around a
    // declaration; never a pause. The plan's `speed.floor` still rules when it is written.
    let near = super::plan_affairs::next_dated_day(state, plan, now)
        .is_some_and(|d| d.saturating_sub(now) <= DATED_NEAR)
        || super::plan_affairs::dated_due(state, plan, now);
    let floor = plan["speed"]["floor"]
        .as_i64()
        .filter(|f| (1..=5).contains(f))
        // at war counts whatever the phase reads: a war with no land front reads as peace work
        // (J2p's gate, 04.18: 'speed 1 -> 2 with heavy peace work' at war with ENG and FRA)
        // in peace never under 3 ("2 speed should not be even used
        // before ww2"): a slow step in peace leaves work a few days later, nothing compounds
        .unwrap_or(if phase == "war" || near || state.war_active {
            1
        } else {
            3
        });
    let mut speed = game;
    while speed > floor && span(speed) > 24 {
        speed -= 1;
    }
    (speed < game)
        .then(|| {
            format!(
            "; one step of {recent:.0} s spans {} game hours at speed {game}: speed {speed} ({} game hours a step)",
            span(game),
            span(speed)
        )
        })
        .map_or((game, None), |why| (speed, Some(why)))
}
/// The game days of steps `span_bound` weighs.
const SPAN_DAYS: GameHour = 3;
/// How near a dated declaration lowers `span_bound`'s floor to speed 1 (game hours).
const DATED_NEAR: GameHour = 10 * 24;
/// The longest lead `declare_lead` gives (game hours).
const DECLARE_LEAD_MAX: GameHour = 14 * 24;

/// The target of a planned declaration (`diplomacy` rows with action `declare`) whose earliest
/// date clause lies within DECLARE_LEAD ahead of `now` or up to DECLARE_TAIL behind it, while the
/// target is not at war with us yet. Pure.
#[cfg(test)]
fn dated_declaration_near(plan: &Value, at_war: &[String], now: GameHour) -> Option<String> {
    dated_declarations(plan, at_war, now, DECLARE_LEAD, DECLARE_TAIL)
        .into_iter()
        .next()
}

/// The targets of the planned declarations whose latest date clause lies within `lead` game
/// hours ahead of `now` or up to `tail` behind it, the targets in `at_war` left out. Pure.
/// A declaration past its date that the executor has not found possible (its other clauses do
/// not hold, `dipready:` unset): no war is coming, so it is no war work (S1936: the
/// rule went 3 -> 2 on 1939.08.30 "the declaration on POL is due" while the declaration was held
/// for Czechoslovakia first).
fn held_past_its_date(state: &State, plan: &Value, tag: &str, now: GameHour) -> bool {
    list(plan, "diplomacy").iter().any(|row| {
        if row["action"].as_str() != Some("declare") || row["target"].as_str() != Some(tag) {
            return false;
        }
        let mut at: Vec<GameHour> = Vec::new();
        date_clauses(&row["when"], &mut at);
        let Some(day) = at.into_iter().max() else {
            return false;
        };
        let key = match row["id"].as_str() {
            Some(id) => format!("dipready:dip:id:{id}"),
            None => format!("dipready:dip:declare_war:{tag}"),
        };
        now > day && !state.done.contains_key(&key)
    })
}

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
    // DYNAMIC INSIDE A PHASE (S1936: "why is it at 2 speed right now?
    // ... fix the dynamic time management"): the rule's remembered speed of the phase is what it
    // chose then, never what it must restore now. Its speed follows what it wants now (the step's
    // span lifted, the plan changed): a speed raised to it is adopted, a stale one is not put
    // back (the 01.01 span bound's 2 was restored on 07.07 after the speed had been raised to 3)
    match set {
        None if current == want_internal => Decision::Holds,
        None => Decision::Set(want_internal),
        Some(s) if s == current && current == want_internal => Decision::Keep,
        // the rule's own speed while it wants another now
        Some(s) if s == current => Decision::Set(want_internal),
        // raised or lowered to what the rule wants now: adopted
        Some(_) if current == want_internal => Decision::Holds,
        // changed while the game ran at the rule's speed: a human chose it
        Some(s) if before == Some((s, true)) => Decision::Human,
        // changed across a pause or before the rule saw it run (a launcher's unpause, its
        // start speed): the rule's speed now
        Some(_) => Decision::Set(want_internal),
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

/// done key: the wall second the rule first saw the game paused (cleared when it runs).
const PAUSED_SINCE: &str = "spdw:paused_since";
/// done key: the wall second of the last try to resume a pause.
const RESUME_TRIED: &str = "spdw:resume_tried";
/// Wall seconds a pause nobody marked stands before the rule resumes it (FT row 4: the
/// passing criterion is no pause longer than 60 s without an owner or host marker).
const PAUSE_GRACE: i64 = 45;

/// FT row 4 (S1936: the game paused itself at its monthly autosave, 1945.09.01.03,
/// and stood paused 6 h 30 min; `decide` keeps any pause): only when the plan says the agent is
/// alone in the game (`speed.alone`; in multiplayer a pause is a host's), a pause with no marker
/// (the plan's `speed.hold_pause`, a HOLD file in the run folder) is resumed after PAUSE_GRACE
/// wall seconds and the resume is logged with how long the game stood. The executor never
/// pauses in a campaign, so a pause it sees is the game's, a host's or a human's; a human who
/// wants the game to stand writes the marker. Some(line) when it acted.
fn resume_unmade_pause(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
) -> Result<Option<String>> {
    let real = real_secs();
    let since = *state.done.entry(PAUSED_SINCE.into()).or_insert(real);
    // MULTIPLAYER: an unexplained pause is undone only when the plan says the agent is alone in
    // the game (`speed.alone`); otherwise a pause is a host's or another player's, and stands
    let alone = plan["speed"]["alone"] == json!(true) && clock_owned(plan);
    let marked = !alone
        || plan["speed"]["hold_pause"] == json!(true)
        || state
            .issues
            .run_dir()
            .is_some_and(|d| d.join("HOLD").exists());
    let stood = real.saturating_sub(since);
    if marked || stood < PAUSE_GRACE {
        return Ok(None);
    }
    if state
        .done
        .get(RESUME_TRIED)
        .is_some_and(|at| real.saturating_sub(*at) < PAUSE_GRACE)
    {
        return Ok(None);
    }
    state.done.insert(RESUME_TRIED.into(), real);
    let (ok, why) = state.act(tools, lease, "hoi4_time", json!({"paused": false}), "spd")?;
    let _ = state.round.worked();
    if ok {
        state.done.remove(PAUSED_SINCE);
    }
    let line = format!(
        "the game stood paused {stood} s with no owner or host marker (speed.hold_pause, a HOLD \
         file): resumed: {ok} {why}"
    );
    eprintln!("[speed_resume] {line}");
    super::plan_manage::note(state, RULE, line.clone());
    Ok(Some(line))
}

/// The fast lane: at most one `hoi4_time` a phase (and again after a launcher's unpause).
/// WHETHER THE AGENT OWNS THE CLOCK: `speed.owner` "agent" (the default) or "none" (multiplayer,
/// a host, a session whose clock is someone else's): with "none" no speed and no pause is ever
/// written by the plan's rules (the speed rule, the resume of a pause, the date stop's pause);
/// the core's speed writer reads the same key. Pure.
pub(crate) fn clock_owned(plan: &Value) -> bool {
    plan["speed"]["owner"] != json!("none")
}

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
    // the executor core owns the speed and the resume of an unmade pause (exec_loop's
    // SpeedPolicy::want, one writer): this rule would set it back and the two would fight.
    // Only a core the plan turns on writes the clock: the server hosts the core's thread in
    // every run (main.rs, HOI4_CORE_HOST), but it attaches only to a plan with `executor.core`
    // (protocol.rs core_host); the hosted flag alone leaves a plan without the core with no
    // speed writer at all. The backlog rule writes whenever the core is off; the weight rule
    // keeps its old reading of the hosted flag (changing it changes every run's speed)
    if plan["executor"]["core"] == json!(true) {
        return Ok(None);
    }
    if backlog_on(plan) {
        return backlog_step(state, tools, plan, lease, now);
    }
    if super::units_lane_hosted() {
        return Ok(None);
    }
    if !clock_owned(plan) {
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
    if paused {
        if let Some(line) = resume_unmade_pause(state, tools, plan, lease)? {
            return Ok(Some(line));
        }
    } else {
        state.done.remove(PAUSED_SINCE);
    }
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
    if state.round.work_days.is_empty() {
        for back in (0..HEAVY_DAYS as GameHour).rev() {
            state.round.work_day((now / 24 - back) * 24, f64::INFINITY);
        }
    }
    state.round.acted_at.get_or_insert(now);
    let preparing = super::plan_operation::preparing(state);
    // heavy is weighed against the speed it would be done at (plan_run.rs HEAVY_GAME_DAYS): work
    // the executor cannot do in time at 4 holds 3; work it cannot do in time at 5 keeps 5 off
    let heavy4 = state.round.heavy_days(heavy_day_ms(state, 4));
    let heavy5 = state.round.heavy_days(heavy_day_ms(state, 5));
    let window: Vec<GameHour> = heavy4
        .iter()
        .copied()
        .filter(|d| now / 24 - d < HEAVY_WINDOW / 24)
        .collect();
    // S1936: starved lanes held
    // 3 through the whole peace ('50 lanes starved'); a slow executor is no reason to keep the
    // game slow when nothing is due. Speed 3 holds only while a tick really ended at its budget
    // with rows fallen due and not reached (DUE_CUT, set by the runner), within the last day.
    let starved = super::starved_lanes(state, now);
    let due_cut = state
        .done
        .get(DUE_CUT)
        .is_some_and(|at| now.saturating_sub(*at) < 24);
    let heavy_sustained = preparing || window.len() >= HEAVY_DAYS || due_cut;
    // a human in the game (multiplayer, a human host, or a speed a human chose in this run):
    // only the human may choose speed 5. The executor is alone only when the plan says so
    // (`speed.alone`, set by an unattended harness) and no human's speed change was seen.
    let alone =
        plan["speed"]["alone"] == json!(true) && !state.done.contains_key("spdw:human_seen");
    // no work heavy at 5 taken for EMPTY_QUIET (minor picks run through speed 5)
    let heavy_quiet = heavy5
        .last()
        .is_none_or(|d| (now / 24).saturating_sub(*d) >= EMPTY_QUIET / 24);
    let rhythm = heavy5
        .iter()
        .filter(|d| (now / 24).saturating_sub(**d) < RHYTHM / 24)
        .count() as GameHour
        * DWELL_GAME
        <= RHYTHM;
    let empty = !war && !heavy_sustained && heavy_quiet && rhythm && fresh == 0;
    let now_phase: Option<&str> = ["war", "peace", "wait", "far"]
        .into_iter()
        .find(|p| state.done.contains_key(&format!("spd:phase:{p}")));
    let far_at = state.done.get("spd:phase:far").copied();
    let real = real_secs();
    // 5 ends at once for work heavy at 4; work heavy only at 5 (a few game days lost to it at 5)
    // ends 5 once 5 has held its dwell (no 5-spell of a day or two for one mid-weight order)
    let far_held = far_at.is_some_and(|at| now.saturating_sub(at) >= DWELL_GAME)
        && state
            .done
            .get("spdw:changed_real")
            .is_none_or(|at| real.saturating_sub(*at) >= DWELL_REAL);
    let since_far =
        |days: &[GameHour]| far_at.is_some_and(|at| days.last().is_some_and(|d| *d >= at / 24));
    let heavy_since_far = since_far(&heavy4) || (far_held && since_far(&heavy5));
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
        // 5 in a stretch without heavy work whose last fortnight fits in days at 5
        // ("speed 5 can run through minor picks"); over 56 days one busy fortnight barred 5
        // for two months (bu193fa: never 5). Heavy work, a war or a new omission end it at once.
        far_ok: alone && empty && light_at(state, 5, now, LOAD_WINDOW),
        far_exit: !alone || heavy_since_far || heavy_sustained || fresh > 0,
        dwell_over,
    };
    // why a faster speed is not taken now (the hold's reason, logged at every hold: bu193c ran
    // at 3 from 09.01 to 11.27 with no line saying why)
    let held_by = if due_cut {
        "a tick ended at its budget with due rows not reached"
    } else if !calm.dwell_over {
        "the chosen speed holds its dwell (14 game days and 90 real seconds since the last change)"
    } else if calm.heavy_sustained {
        "heavy work the executor cannot do in time at the faster speed is under way"
    } else if !calm.light {
        "the executor's load at the faster speed is not light"
    } else if !calm.far_ok {
        "speed 5 waits for a stretch without heavy work (or speed.alone is off)"
    } else {
        "nothing holds a faster speed"
    };
    let phase = next_phase(now_phase, war, calm);
    if now_phase != Some(phase) {
        state.done.retain(|k, _| !k.starts_with("spd:"));
        state.done.insert(format!("spd:phase:{phase}"), now);
        if now_phase.is_some() {
            state.done.insert("spdw:changed".into(), now);
            state.done.insert("spdw:changed_real".into(), real);
        }
    }
    let (game, slowed) = span_bound(state, plan, wanted(plan, phase), phase, now);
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
        (None, "far") => " in a stretch without heavy work (no heavy order for 2 days, heavy work no more than once a dwell, no new omission; minor picks are done at 5)".to_string(),
        (None, "wait") => " with only minor work due (picks, power, decisions)".to_string(),
        (None, _) => format!(
            " with heavy peace work under way (production, construction, armies, templates, air, an operation preparing){}{}",
            if starved > 0 {
                format!("; {starved} lane(s) starved")
            } else {
                String::new()
            },
            if fresh > 0 {
                format!("; {fresh} new omission(s)")
            } else {
                String::new()
            }
        ),
    };
    let against = against + slowed.as_deref().unwrap_or("");
    let mut decision = decide(current, paused, want, set, human, before);
    // the run's own player set this speed through the server (an unpause at its brief's speed):
    // an agent of the system, not a human at the keyboard; the rule's speed again (t1939m,
    // the player unpaused at game speed 3 on 30 August, the rule took it for a
    // human's choice and kept speed 3 through the declaration it wanted at speed 2)
    if decision == Decision::Human && agent_speed_recent() {
        decision = Decision::Set(want);
    }
    if matches!(decision, Decision::Keep | Decision::Holds) {
        let line = format!(
            "speed {} held for the {phase} phase{against}; {held_by}",
            current + 1
        );
        // stderr only when the reason changes (one line per hold, not per beat)
        if super::plan_manage::note_of(state, "speed_hold") != Some(line.as_str()) {
            eprintln!("[speed_hold] {line}");
        }
        super::plan_manage::note(state, "speed_hold", line);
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
            let _ = state.round.worked();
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

// ---------------------------------------------------------------------------------------------
// THE SPEED BY MEASURED BACKLOG (plan key `speed.rule` "backlog": speed 5 as
// much as circumstances allow, moving between 3, 4 and 5; speed 2 only at war and only while
// execution problems stop necessary orders from going through at a higher speed, and up again as
// soon as possible; never a pause, never an artificial hourly hold).
//
// The rule reads only measurements: the age of the oldest pending necessary order against its
// kind's tolerance, the age of the picture decisions are made on against one decision cycle,
// orders verified against orders decided per game hour, necessary orders dropped stale, and
// whether the country is at war and fighting. Up a step when the backlog has been clearing at the
// speed held, and the worst age measured at it still fits at the next speed (ages in game hours
// scale with the game hour's wall length, measured per speed). Down a step only when necessary
// orders are not getting through. Floor 3; 2 only at war, fighting, on that evidence. The
// hysteresis is the measurements' own: a step needs at least one tolerance of game time measured
// at the speed held, and the mean margin must clear zero by more than its standard error (noisy
// rows need more rows). An input that could not be read is UNKNOWN: named in the row, it never
// moves the speed, and an unknown throughput asks for a second tolerance of evidence before a
// step up. Every change is one row {from, to, why, inputs, evidence} for the record and the
// narration.
// ---------------------------------------------------------------------------------------------

/// One measurement of the backlog, taken once a decision cycle (THE SEAM: the core fills it from
/// its outbox numbers, the tick path from its own counters). None: UNKNOWN.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Backlog {
    pub hour: GameHour,
    /// the game's speed now (1-5) and whether it is paused
    pub speed: Option<u8>,
    pub paused: bool,
    /// at war with anyone; fighting (an operation executing, a war of ours declared lately, own
    /// losses or states lost lately: `war_reason`)
    pub at_war: Option<bool>,
    pub fighting: Option<bool>,
    /// game hours the oldest pending NECESSARY order has waited (0: none pending)
    pub oldest_necessary_h: Option<GameHour>,
    /// the smallest post tolerance (game hours) of the necessary kinds pending or decided lately
    pub tolerance_h: Option<GameHour>,
    /// game hours old the picture decisions are made on is, and the game hours one decision
    /// cycle covers
    pub picture_age_h: Option<f64>,
    pub cycle_h: Option<f64>,
    /// pending orders by urgency: [units in contact or with a deadline, other necessary, the rest]
    pub pending: [usize; 3],
    /// orders verified and decided per game hour over the last cycle
    pub verified_per_h: Option<f64>,
    pub decided_per_h: Option<f64>,
    /// necessary orders dropped stale (cut by age, not by the picture) this cycle
    pub stale_necessary: usize,
    /// wall milliseconds of one game hour at the speed read now (measured by the caller)
    pub hour_ms: Option<f64>,
    /// wall milliseconds of our own reads per game hour over the last cycle (they run on the
    /// game's main thread: reads by need shorten the hour at speed 5)
    pub read_ms_per_h: Option<f64>,
}

impl Backlog {
    /// The inputs that could not be read, by name.
    pub fn unknown(&self) -> Vec<&'static str> {
        let mut u = Vec::new();
        for (name, missing) in [
            ("speed", self.speed.is_none()),
            ("at_war", self.at_war.is_none()),
            ("fighting", self.fighting.is_none()),
            ("oldest_necessary_h", self.oldest_necessary_h.is_none()),
            ("tolerance_h", self.tolerance_h.is_none()),
            ("picture_age_h", self.picture_age_h.is_none()),
            ("cycle_h", self.cycle_h.is_none()),
            ("verified_per_h", self.verified_per_h.is_none()),
            ("decided_per_h", self.decided_per_h.is_none()),
            ("hour_ms", self.hour_ms.is_none()),
        ] {
            if missing {
                u.push(name);
            }
        }
        u
    }

    /// The row's inputs, for the decision row.
    pub fn json(&self) -> Value {
        json!({"hour": self.hour, "speed": self.speed, "paused": self.paused, "at_war": self.at_war,
            "fighting": self.fighting, "oldest_necessary_h": self.oldest_necessary_h,
            "tolerance_h": self.tolerance_h, "picture_age_h": self.picture_age_h, "cycle_h": self.cycle_h,
            "pending": {"urgent": self.pending[0], "necessary": self.pending[1], "other": self.pending[2]},
            "verified_per_h": self.verified_per_h, "decided_per_h": self.decided_per_h,
            "stale_necessary": self.stale_necessary, "hour_ms": self.hour_ms, "read_ms_per_h": self.read_ms_per_h,
            "unknown": self.unknown()})
    }

    /// Whether necessary orders get through, as a signed margin in tolerances (positive: the
    /// oldest is inside its tolerance; a stale drop is a full tolerance over; verified behind
    /// decided while necessary orders wait counts its shortfall). None: UNKNOWN.
    fn order_margin(&self) -> Option<f64> {
        let tol = self.tolerance_h.filter(|t| *t > 0)? as f64;
        let age = self.oldest_necessary_h? as f64;
        let mut m = 1.0 - age / tol;
        if self.stale_necessary > 0 {
            m = m.min(-1.0);
        }
        let waiting = self.pending[0] + self.pending[1] > 0;
        if let (true, Some(v), Some(d)) = (waiting, self.verified_per_h, self.decided_per_h) {
            if d > 0.0 && v < d {
                m = m.min(v / d - 1.0);
            }
        }
        Some(m)
    }
}

/// WHAT AN ORDER'S DELAY COSTS NOW (necessity by the cost of delay, not
/// one tolerance for every situation). Fighting, at war, or at peace with a planned war inside its
/// run-up, units move by the hour: a units order some hours late meets positions that are gone, so
/// its wait counts against its kind's tolerance (`Hours`). At peace with no war in its run-up,
/// every kind's order (economy, research, construction, training, structure, a garrison move)
/// delayed d game hours costs d hours of its own line's output; a step down shortens that wait by
/// the same game hours it takes from the whole country's output over the same wall time (the
/// wait's wall length is the same work; a slower hour stretches the game for everything), and one
/// line is less than the whole: a delay never pays for a step down (`Output`). Only an order lost
/// (dropped stale) is not getting through there. The picture the decisions are made on needs the
/// age its decisions tolerate: a decision cycle while units move by the hour, the daily tick of
/// the economy's pools and queues at peace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Situation {
    /// at war with units fighting
    Fighting,
    /// at war, no unit order lately moving by the hour
    War,
    /// at peace with a planned war inside its run-up, or the plan's war dates UNKNOWN
    WarDue,
    /// at peace, no planned war inside its run-up
    Peace,
    /// at war or not: UNKNOWN (counted as war)
    Unknown,
}

impl Situation {
    fn name(self) -> &'static str {
        match self {
            Situation::Fighting => "fighting",
            Situation::War => "war",
            Situation::WarDue => "war_due",
            Situation::Peace => "peace",
            Situation::Unknown => "at_war_unknown",
        }
    }

    /// Whether an order's wait costs by the hour (units in contact, a deployment before a war).
    fn hours_matter(self) -> bool {
        self != Situation::Peace
    }
}

/// ONE PLANNED WAR AS THE PLAN PLACES IT IN TIME: a `diplomacy` row with action `declare`, its
/// planned day (`plan_affairs::row_planned_day`: its `war_day`, a date in its `when`, else the
/// route's `expect`: the same day the dated lane works it on), its preparation's start (the
/// earliest dated `prepare_from` of the plan's `operations` or `_layout` theatres against its
/// target) and its end (the row's `latest`). The run-up is the plan's own preparation; a war
/// whose preparation is undated takes the longest preparation the plan gives another war (named);
/// none dated: UNKNOWN, due from now.
#[derive(Clone, Debug, PartialEq)]
struct PlanWar {
    id: String,
    target: String,
    due: GameHour,
    /// the preparation's start; None: UNKNOWN (counts as begun)
    prep_from: Option<GameHour>,
    /// where the run-up comes from (a row id, or why it is UNKNOWN)
    prep_src: String,
    /// the row's `latest`; None: none given (due until declared)
    end: Option<GameHour>,
}

/// The plan's wars and the declaration rows the rule cannot place in time (no planned day).
#[derive(Clone, Debug, Default, PartialEq)]
struct PlanWars {
    wars: Vec<PlanWar>,
    unplaced: Vec<String>,
}

thread_local! {
    /// the plan's wars, noted by `backlog_ceiling` on the thread that then judges; None: not
    /// noted (UNKNOWN)
    static PLAN_WARS: std::cell::RefCell<Option<PlanWars>> = const { std::cell::RefCell::new(None) };
}

/// The earliest preparation start the plan dates for a war on `target`: `operations` rows'
/// `prepare_from` date clause (its lower bound), `_layout` theatres' `prepare_from` date. Pure.
fn prep_start(plan: &Value, target: &str) -> Option<(GameHour, String)> {
    let against = |row: &Value| {
        row["enemies"]
            .as_array()
            .is_some_and(|e| e.iter().any(|t| t.as_str() == Some(target)))
    };
    let mut best: Option<(GameHour, String)> = None;
    let mut take = |h: GameHour, id: &str| {
        if best.as_ref().is_none_or(|(b, _)| h < *b) {
            best = Some((h, id.to_string()));
        }
    };
    for op in list(plan, "operations").iter().filter(|r| against(r)) {
        let mut at = Vec::new();
        date_clauses(&op["prepare_from"], &mut at);
        if let Some(h) = at.into_iter().max() {
            take(h, op["id"].as_str().unwrap_or("operation"));
        }
    }
    for th in list(plan, "_layout").iter().filter(|r| against(r)) {
        if let Some(h) = th["prepare_from"].as_str().and_then(super::date_hour) {
            take(h, th["id"].as_str().unwrap_or("theatre"));
        }
    }
    best
}

/// The plan's wars (`PlanWar`). Pure.
fn plan_wars(plan: &Value) -> PlanWars {
    let mut out = PlanWars::default();
    for row in list(plan, "diplomacy") {
        if row["action"].as_str() != Some("declare") {
            continue;
        }
        let id = row["id"]
            .as_str()
            .or(row["target"].as_str())
            .unwrap_or("declare")
            .to_string();
        let Some(due) = super::plan_affairs::row_planned_day(row) else {
            out.unplaced.push(id);
            continue;
        };
        let target = row["target"].as_str().unwrap_or_default().to_string();
        let (prep_from, prep_src) = match prep_start(plan, &target) {
            Some((h, src)) => (Some(h.min(due)), src),
            None => (None, String::new()),
        };
        out.wars.push(PlanWar {
            id,
            target,
            due,
            prep_from,
            prep_src,
            end: super::plan_affairs::row_latest_day(row),
        });
    }
    // an undated preparation: the plan's longest dated one stands for it (named), else UNKNOWN
    let longest = out
        .wars
        .iter()
        .filter_map(|w| w.prep_from.map(|p| (w.due - p, w.prep_src.clone())))
        .max_by_key(|(h, _)| *h);
    for w in out.wars.iter_mut().filter(|w| w.prep_from.is_none()) {
        match &longest {
            Some((h, src)) => {
                w.prep_from = Some(w.due - h);
                w.prep_src =
                    format!("undated: the plan's longest preparation ({src}, {h} h) stands for it");
            }
            None => w.prep_src = "UNKNOWN: the plan dates no preparation (counted as begun)".into(),
        }
    }
    out
}

/// Notes the plan's wars for the rule's cost of delay (`backlog_ceiling` calls it every
/// judgement, on the judging thread).
pub fn note_plan_wars(plan: &Value) {
    let wars = plan_wars(plan);
    PLAN_WARS.with(|c| *c.borrow_mut() = Some(wars));
}

/// Where the plan's wars stand at `hour` while we are at peace: the war in its preparation or
/// past its planned day and not declared (the one past its day first, else the nearest), as the
/// row's `war_due` value, and whether a planned day has slipped. Ok(None): none due; Err: the
/// plan's wars were not noted (UNKNOWN).
fn war_due(hour: GameHour) -> std::result::Result<Option<(Value, bool)>, ()> {
    PLAN_WARS.with(|c| {
        let wars = c.borrow();
        let wars = wars.as_ref().ok_or(())?;
        let active = wars
            .wars
            .iter()
            .filter(|w| w.prep_from.is_none_or(|p| hour >= p) && w.end.is_none_or(|e| hour <= e));
        let pick = active.min_by_key(|w| (hour <= w.due, (w.due - hour).abs()));
        if let Some(w) = pick {
            let slip = hour > w.due;
            return Ok(Some((
                json!({"row": w.id, "target": w.target, "due_h": w.due - hour, "run_up_h": w.prep_from.map(|p| w.due - p),
                    "run_up_from": w.prep_src, "end_h": w.end.map(|e| e - hour), "slipped_h": slip.then_some(hour - w.due),
                    "unplaced": wars.unplaced}),
                slip,
            )));
        }
        if !wars.unplaced.is_empty() {
            return Ok(Some((json!({"row": "UNKNOWN", "unplaced": wars.unplaced,
                "why": "declaration rows with no planned day: a war may be due"}), false)));
        }
        Ok(None)
    })
}

/// The situation the cost of delay is judged in (`Situation`), the planned war's numbers (or
/// "UNKNOWN") and whether its planned day slipped at peace.
fn situation_of(b: &Backlog) -> (Situation, Value, bool) {
    match (b.at_war, b.fighting) {
        (None, _) => (Situation::Unknown, Value::Null, false),
        (Some(true), Some(true)) => (Situation::Fighting, Value::Null, false),
        (Some(true), _) => (Situation::War, Value::Null, false),
        (Some(false), _) => match war_due(b.hour) {
            Err(()) => (Situation::WarDue, json!("UNKNOWN"), false),
            Ok(Some((due, slip))) => (Situation::WarDue, due, slip),
            Ok(None) => (Situation::Peace, Value::Null, false),
        },
    }
}

impl Backlog {
    /// The order margin by what a delay costs in `sit`: where hours matter, `order_margin`. At
    /// peace one order's wait costs only its line's output, so a wait inside the daily tick (the
    /// economy's own rhythm, POST_TOLERANCE_OTHER) never steps down; but a wait that grows past
    /// it while necessary orders are pending, or the pending necessary orders growing in number
    /// while the oldest is past its kind's tolerance (`prev_pending`: the last row's count), is
    /// execution trouble in any situation and counts; an order dropped stale is lost: a full
    /// tolerance over. Returns the margin and whether the wait was counted.
    fn order_margin_in(&self, sit: Situation, prev_pending: Option<usize>) -> Option<(f64, bool)> {
        if sit.hours_matter() {
            return self.order_margin().map(|m| (m, true));
        }
        if self.stale_necessary > 0 {
            return Some((-1.0, true));
        }
        let wait = self.oldest_necessary_h? as f64;
        let tol = self.tolerance_h.filter(|t| *t > 0)? as f64;
        let day = crate::exec_loop::POST_TOLERANCE_OTHER.0 as f64;
        let pending = self.pending[0] + self.pending[1];
        let outgrown = pending > 0 && wait > tol.max(day);
        let more = prev_pending.is_some_and(|p| pending > p) && wait > tol;
        Some(match (outgrown, more) {
            (true, _) => (1.0 - wait / tol.max(day), true),
            (false, true) => (1.0 - wait / tol, true),
            _ => (1.0, false),
        })
    }

    /// The game hours of picture age the decisions pending in `sit` tolerate: one decision cycle
    /// where hours matter, the economy's daily tick at peace. None: UNKNOWN.
    fn picture_need_h(&self, sit: Situation) -> Option<f64> {
        if sit.hours_matter() {
            return self.cycle_h.filter(|c| *c > 0.0);
        }
        Some(crate::exec_loop::POST_TOLERANCE_OTHER.0 as f64)
    }
}

/// One row the rule kept since the speed last changed.
#[derive(Clone, Copy, Debug)]
struct Sample {
    hour: GameHour,
    situation: Situation,
    /// the order margin (down evidence) and the smaller of it and the picture's (up evidence)
    down: f64,
    up: f64,
    /// the ages measured, for the next speed's prediction
    oldest_h: f64,
    picture_h: f64,
    tolerance_h: f64,
    cycle_h: f64,
    rates_known: bool,
    /// the pending necessary orders (urgent and necessary) at this row
    pending_n: usize,
}

/// The rule's memory: the speed it holds (the game's 1-5), the rows since its last change, the
/// wall length of a game hour per speed (measured), and the last hold's reason (logged when it
/// changes).
#[derive(Clone, Debug, Default)]
pub struct BacklogRule {
    pub held: Option<u8>,
    samples: Vec<Sample>,
    hour_ms: std::collections::BTreeMap<u8, f64>,
    pub last_hold: String,
    pub changes: usize,
    /// the game's own wait per game hour at each speed (ms; `game_speed_wait_ms`): None UNKNOWN
    pub game_wait_ms: Option<[f64; 5]>,
    /// the session-start authority row was written (`authority_once`)
    pub authority_named: bool,
    /// the last `speed_hold` row (written to stderr at most once a game day) and its hour
    pub last_hold_row: Option<Value>,
    last_hold_hour: Option<GameHour>,
    /// THE CORE'S LOOK AT THE GAME: the hour of the last judgement, and since the speed last
    /// changed the judgements, their first hour and the longest gap between two (game hours)
    last_judged: Option<GameHour>,
    judged_rows: usize,
    judged_from: Option<GameHour>,
    max_gap_h: GameHour,
}

/// The general floor (the owner: 3; 2 only at war, fighting, on measured evidence).
pub const BACKLOG_FLOOR: u8 = 3;
/// The war floor (the game's speed 2), taken only on measured execution trouble.
pub const BACKLOG_WAR_FLOOR: u8 = 2;
/// The game's top speed.
pub const GAME_TOP: u8 = 5;

/// Mean and standard error of a series (the standard error is infinite for fewer than two).
fn mean_se(xs: impl Iterator<Item = f64> + Clone) -> (f64, f64) {
    let n = xs.clone().count() as f64;
    if n == 0.0 {
        return (0.0, f64::INFINITY);
    }
    let mean = xs.clone().sum::<f64>() / n;
    if n < 2.0 {
        return (mean, f64::INFINITY);
    }
    let var = xs.map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0);
    (mean, (var / n).sqrt())
}

/// WHO TURNED THE BACKLOG RULE ON, and so whose range it keeps: the plan (`speed.rule`
/// "backlog": the plan's fixed speeds are its ceiling) or the session (HOI4_SPEED_RULE=backlog
/// with a plan that names no rule: the setting carries the owner's direction, newer than the
/// approved plan, so the range is the owner's 3-5, 2 only at war on execution trouble, and the
/// plan's fixed speeds are read as its intent for a runtime without the rule). A plan that names
/// another rule keeps it whatever the session says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleSource {
    Plan,
    Session,
}

/// The source of the backlog rule for this plan and session (None: the rule is off). Pure but for
/// the session setting.
pub fn backlog_source(plan: &Value) -> Option<RuleSource> {
    match plan["speed"]["rule"].as_str() {
        Some("backlog") => Some(RuleSource::Plan),
        Some(_) => None,
        None => session_backlog().then_some(RuleSource::Session),
    }
}

/// The speed keys a plan may fix (the phase speeds and the cap).
const PLAN_SPEED_KEYS: [&str; 5] = ["far", "peace", "wait", "war", "max"];

/// The plan's fixed speeds, in the order of PLAN_SPEED_KEYS (an absent key is left out).
fn plan_fixed_speeds(plan: &Value) -> serde_json::Map<String, Value> {
    PLAN_SPEED_KEYS
        .iter()
        .filter_map(|k| {
            plan["speed"][*k]
                .as_u64()
                .map(|v| (k.to_string(), json!(v)))
        })
        .collect()
}

/// THE CEILING for the backlog rule: by the session, the game's top (the plan's fixed speeds are
/// overtaken, named in the note); by the plan, `backlog_ceiling_of_plan`.
pub fn backlog_ceiling(plan: &Value, at_war: bool) -> (u8, Option<String>) {
    note_plan_wars(plan);
    backlog_ceiling_by(plan, at_war, backlog_source(plan))
}

/// `backlog_ceiling` with the source given. Pure.
pub fn backlog_ceiling_by(
    plan: &Value,
    at_war: bool,
    source: Option<RuleSource>,
) -> (u8, Option<String>) {
    if source != Some(RuleSource::Session) {
        return backlog_ceiling_of_plan(plan, at_war);
    }
    let fixed = plan_fixed_speeds(plan);
    let note = (!fixed.is_empty()).then(|| {
        let list: Vec<String> = fixed.iter().map(|(k, v)| format!("{k} {v}")).collect();
        format!(
            "the plan fixes {} with no speed rule; the session rule backlog (the owner's direction, newer than the plan) \
             keeps the range {BACKLOG_FLOOR}-{GAME_TOP}, {BACKLOG_WAR_FLOOR} only at war on execution trouble: the \
             plan's speeds are its intent for a runtime without the rule, not a ceiling",
            list.join(" / ")
        )
    });
    (GAME_TOP, note)
}

/// THE SESSION-START DECISION ROW of the rule's authority: which source wins over the plan's fixed
/// speeds and why, with both sides as inputs. None when the rule is off. Pure but for the session
/// setting (`backlog_authority_by` is pure).
pub fn backlog_authority(plan: &Value) -> Option<Value> {
    backlog_authority_by(plan, backlog_source(plan))
}

/// `backlog_authority` with the source given. Pure.
pub fn backlog_authority_by(plan: &Value, source: Option<RuleSource>) -> Option<Value> {
    let source = source?;
    let fixed = plan_fixed_speeds(plan);
    let (peace, conflict_peace) = backlog_ceiling_by(plan, false, Some(source));
    let (war, conflict_war) = backlog_ceiling_by(plan, true, Some(source));
    let (wins, why) = match source {
        RuleSource::Session if fixed.is_empty() => ("session", "the plan fixes no speed: the session rule's range applies"),
        RuleSource::Session => (
            "session",
            "the session setting HOI4_SPEED_RULE=backlog carries the owner's direction, newer than the approved plan \
             (speed 5 as much as circumstances allow, 3-5, 2 only at war while execution trouble stops necessary \
             orders, never a pause); the plan is strategic intent, not a script, and is not edited",
        ),
        RuleSource::Plan => ("plan", "the plan itself names the rule (speed.rule backlog): its fixed speeds are its ceiling"),
    };
    Some(json!({
        "by": "plan_speed:backlog", "kind": "speed_authority",
        "inputs": {
            "plan": {"speed": fixed, "rule": plan["speed"]["rule"]},
            "session": {"rule": if source == RuleSource::Session { json!("backlog") } else { Value::Null }},
            "clock": if clock_owned(plan) { "ours" } else { "not_ours" },
        },
        "source": if source == RuleSource::Session { "session" } else { "plan" },
        "wins": wins, "why": why,
        "range": {"floor": BACKLOG_FLOOR, "war_floor": BACKLOG_WAR_FLOOR,
            "war_floor_when": "at war, fighting, with necessary orders measured not getting through",
            "ceiling_peace": peace, "ceiling_war": war, "pause": false},
        "plan_conflict": conflict_peace.or(conflict_war),
    }))
}

/// THE PLAN'S CEILING for the backlog rule (the plan is the intent; the rule never goes above
/// it): `speed.max`; else, when the plan fixes the phase speeds, the war phase's at war and the
/// highest of the other phases' in peace; else the game's top. Some(note) names the conflict when
/// the plan holds the speed below the owner's range (3-5, 2 at war). Pure.
pub fn backlog_ceiling_of_plan(plan: &Value, at_war: bool) -> (u8, Option<String>) {
    let sp = &plan["speed"];
    let fixed = |k: &str| sp[k].as_u64().map(|v| v.clamp(1, GAME_TOP as u64) as u8);
    let (ceiling, source) = if let Some(m) = fixed("max") {
        (m, "speed.max".to_string())
    } else if at_war && fixed("war").is_some() {
        (fixed("war").unwrap_or(GAME_TOP), "speed.war".to_string())
    } else if let Some(m) = ["peace", "wait", "far"]
        .iter()
        .filter_map(|k| fixed(k))
        .max()
    {
        (m, "speed.peace/wait/far".to_string())
    } else {
        return (GAME_TOP, None);
    };
    let floor = if at_war {
        BACKLOG_WAR_FLOOR
    } else {
        BACKLOG_FLOOR
    };
    let note = (ceiling < GAME_TOP).then(|| {
        format!(
            "the plan's {source} holds the speed at most {ceiling}{}: the rule keeps it there (the owner's range is {}-{GAME_TOP})",
            if ceiling < floor { ", below the rule's floor" } else { "" },
            floor
        )
    });
    (ceiling, note)
}

impl BacklogRule {
    /// The authority row once per rule memory (the session's start): `backlog_authority`.
    pub fn authority_once(&mut self, plan: &Value) -> Option<Value> {
        if self.authority_named {
            return None;
        }
        self.authority_named = true;
        backlog_authority(plan)
    }

    /// The wall milliseconds of a game hour at `speed`: measured; else, from the speed nearest
    /// measured, the game's own wait at `speed` plus the work measured above the game's wait
    /// there (the game's defines: its speeds are not evenly spaced, 5 has no wait at all); the
    /// defines unread, scaled by this Mac's measured day lengths (DAY_MS_DEFAULT).
    pub fn hour_ms_at(&self, speed: u8) -> Option<f64> {
        if let Some(v) = self.hour_ms.get(&speed) {
            return Some(*v);
        }
        let (s, v) = self
            .hour_ms
            .iter()
            .min_by_key(|(s, _)| (i16::from(**s) - i16::from(speed)).abs())?;
        let i = |x: u8| (x.clamp(1, GAME_TOP) - 1) as usize;
        if let Some(w) = self.game_wait_ms {
            return Some(w[i(speed)] + (v - w[i(*s)]).max(0.0));
        }
        let d = |x: u8| DAY_MS_DEFAULT[i(x)] as f64;
        Some(v * d(speed) / d(*s))
    }

    /// One measurement; `ceiling` is the plan's (backlog_ceiling). Returns the decision row of a
    /// change (the caller writes the speed when the clock is its own; otherwise the row is the
    /// intent). Never a pause.
    /// `owned`: the clock is the agent's; when it is not (multiplayer, a host), the rule follows
    /// the speed the game runs at and its rows are the intent.
    pub fn judge(&mut self, b: &Backlog, ceiling: u8, owned: bool) -> Option<Value> {
        // the game hours since the core last looked (a judgement is one look at the picture)
        let gap = self.last_judged.map(|h| (b.hour - h).max(0));
        self.last_judged = Some(b.hour);
        self.judged_rows += 1;
        self.judged_from.get_or_insert(b.hour);
        self.max_gap_h = self.max_gap_h.max(gap.unwrap_or(0));
        if let (false, Some(s), Some(h)) = (owned, b.speed, self.held) {
            if s != h {
                self.held = Some(s);
                self.samples.clear();
            }
        }
        if let (Some(s), Some(ms), false) = (b.speed, b.hour_ms, b.paused) {
            if ms > 0.0 {
                let e = self.hour_ms.entry(s).or_insert(ms);
                // smoothed over the rows: one stalled read does not make the speed's hour
                *e = (*e * self.samples.len() as f64 + ms) / (self.samples.len() as f64 + 1.0);
            }
        }
        let fighting = b.fighting == Some(true) && b.at_war == Some(true);
        let floor = if fighting {
            BACKLOG_WAR_FLOOR
        } else {
            BACKLOG_FLOOR
        };
        let ceiling = ceiling.clamp(1, GAME_TOP);
        let first = self.held.is_none();
        let held = *self
            .held
            .get_or_insert(b.speed.unwrap_or(ceiling).min(ceiling));
        let row = |to: u8, why: String, ev: Value| {
            json!({"by": "plan_speed:backlog", "kind": "speed_choice", "hour": b.hour, "from": held, "to": to,
                "why": why, "inputs": b.json(), "evidence": ev, "floor": floor, "ceiling": ceiling})
        };
        // the bounds first: the plan's ceiling, the floor out of war (2 only while fighting)
        if owned && held > ceiling {
            return Some(self.change(
                ceiling,
                row(ceiling, "the plan's ceiling is lower".into(), Value::Null),
            ));
        }
        let general = BACKLOG_FLOOR.min(ceiling);
        if owned && held < general && !fighting {
            let why = format!("speed {held} is for a war with execution trouble only: no fighting now (at_war {:?}, fighting {:?})", b.at_war, b.fighting);
            return Some(self.change(general, row(general, why, Value::Null)));
        }
        if owned && first && b.speed.is_some_and(|s| s != held) {
            return Some(self.change(
                held,
                row(
                    held,
                    "the rule's first speed: the game's, within the plan's ceiling".into(),
                    Value::Null,
                ),
            ));
        }
        let (sit, war_due, slipped) = situation_of(b);
        if b.paused || b.speed.is_none() {
            self.hold(
                b,
                sit,
                "paused or the speed unread: no measurement (a pause is never the rule's)",
                Value::Null,
            );
            return None;
        }
        // the speed read is not the one held (a write on its way, a human, a host): the rows
        // measure the speed the game runs at, so nothing is judged until it shows the held one
        if b.speed != Some(held) {
            self.hold(
                b,
                sit,
                &format!(
                    "the game runs at {:?}, the rule holds {held}: waiting for it to show",
                    b.speed
                ),
                Value::Null,
            );
            return None;
        }
        // the margins by what a delay costs now (Situation): the picture's against the age the
        // pending decisions tolerate
        let need_pic = b.picture_need_h(sit);
        let pic = need_pic.and_then(|c| Some(1.0 - b.picture_age_h? / c));
        if self.samples.last().is_some_and(|s| s.situation != sit) {
            self.samples.clear();
        }
        let prev_pending = self.samples.last().map(|s| s.pending_n);
        let (Some((down, counted)), Some(pic)) = (b.order_margin_in(sit, prev_pending), pic) else {
            self.hold(
                b,
                sit,
                &format!(
                    "UNKNOWN inputs {:?}: the speed does not move on them",
                    b.unknown()
                ),
                Value::Null,
            );
            return None;
        };
        // a change of situation (a war declared, its run-up begun) started the evidence afresh
        // above: the rows before it measured another cost of delay
        let counted_h = if counted {
            b.oldest_necessary_h.unwrap_or(0) as f64
        } else {
            0.0
        };
        // THE CORE MUST SEE THE GAME: the hours between two looks must stay inside what the
        // decisions tolerate (the smallest tolerance of the kinds pending or decided lately where
        // hours matter; at peace every game day at least once, the economy's daily tick); a longer
        // gap is down evidence at any speed (speed 5 holds only while the core keeps looking)
        let gap_need = if sit.hours_matter() {
            b.tolerance_h.filter(|t| *t > 0)
        } else {
            Some(crate::exec_loop::POST_TOLERANCE_OTHER.0)
        };
        let gap_m = match (gap, gap_need) {
            (Some(g), Some(n)) => 1.0 - g as f64 / n as f64,
            _ => 1.0,
        };
        // A PLANNED DAY SLIPPED at peace (the declaration past its day, not out): the work that
        // must precede it is not getting through: down evidence until it is done
        let down = if slipped {
            down.min(gap_m).min(-1.0)
        } else {
            down.min(gap_m)
        };
        self.samples.push(Sample {
            hour: b.hour,
            situation: sit,
            down,
            up: down.min(pic),
            oldest_h: counted_h,
            picture_h: b.picture_age_h.unwrap_or(0.0),
            tolerance_h: b.tolerance_h.unwrap_or(0) as f64,
            cycle_h: need_pic.unwrap_or(0.0),
            rates_known: b.verified_per_h.is_some() && b.decided_per_h.is_some(),
            pending_n: b.pending[0] + b.pending[1],
        });
        // the evidence is the recent rows: at most two tolerances of game time (the most a step
        // asks for), so trouble that cleared stops counting once it is that old
        let keep = 2 * b.tolerance_h.unwrap_or(0);
        self.samples.retain(|s| b.hour - s.hour <= keep);
        let first_h = self.samples.first().map_or(b.hour, |s| s.hour);
        let span = (b.hour - first_h) as f64;
        // the evidence a step needs: one tolerance of game time measured at this speed (the
        // smallest tolerance seen: the most urgent kind sets it)
        let tol = self
            .samples
            .iter()
            .map(|s| s.tolerance_h)
            .fold(f64::INFINITY, f64::min);
        let (dm, dse) = mean_se(self.samples.iter().map(|s| s.down));
        let (um, use_) = mean_se(self.samples.iter().map(|s| s.up));
        let ev = json!({"rows": self.samples.len(), "span_h": span, "need_h": tol, "down_mean": dm, "down_se": dse,
            "up_mean": um, "up_se": use_, "hour_ms": self.hour_ms_at(held),
            "game_wait_ms": self.game_wait_ms.map(|w| w[(held - 1) as usize]), "read_ms_per_h": b.read_ms_per_h,
            "delay_cost": {"situation": sit.name(), "hours_matter": sit.hours_matter(), "war_due": war_due,
                "slipped": slipped, "deploy_h": "UNKNOWN (the plan's preparation stands for it)",
                "wait_counted_h": counted_h, "wait_read_h": b.oldest_necessary_h, "picture_need_h": need_pic},
            "judged": self.judged_json(gap, gap_need, b.hour)});
        // DOWN: necessary orders are not getting through (mean below zero by more than its error)
        if span >= tol && dm + dse < 0.0 {
            let lower = held - 1;
            if lower >= floor {
                let why = format!(
                    "necessary orders are not getting through at speed {held} ({}): order margin {dm:.2} +- {dse:.2} tolerances over {span:.0} game hours (oldest waiting {} h of {} h, {} dropped stale, the core's last look {} h before of {} h){}",
                    sit.name(), b.oldest_necessary_h.unwrap_or(0), b.tolerance_h.unwrap_or(0), b.stale_necessary,
                    gap.unwrap_or(0), gap_need.unwrap_or(0),
                    if slipped { format!("; the planned war's day has passed undeclared ({})", war_due["row"]) } else { String::new() });
                return Some(self.change(lower, row(lower, why, ev)));
            }
            self.hold(b, sit, &format!("behind at speed {held} but at the floor {floor} (2 only at war while fighting)"), ev);
            return None;
        }
        if slipped {
            let why = format!("speed {held}: the planned war's day has passed undeclared ({}): no step up until it is out", war_due["row"]);
            self.hold(b, sit, &why, ev);
            return None;
        }
        // UP: clearing at this speed, and the worst ages measured here still fit at the next
        let rates_known = self.samples.iter().all(|s| s.rates_known);
        let need = if rates_known { tol } else { 2.0 * tol };
        if held < ceiling && span >= need && um - use_ > 0.0 {
            let next = held + 1;
            let (Some(now_ms), Some(next_ms)) = (self.hour_ms_at(held), self.hour_ms_at(next))
            else {
                self.hold(
                    b,
                    sit,
                    "the wall length of a game hour is UNKNOWN: no step up on it",
                    ev,
                );
                return None;
            };
            // the same wall work covers more game hours at the faster speed
            let scale = now_ms / next_ms;
            let fits = self.samples.iter().all(|s| {
                s.oldest_h * scale <= s.tolerance_h && s.picture_h * scale <= s.cycle_h.max(1.0)
            });
            if fits {
                let worst = self.samples.iter().map(|s| s.oldest_h).fold(0.0, f64::max);
                let why = format!(
                    "the backlog cleared at speed {held} ({}) over {span:.0} game hours (margin {um:.2} +- {use_:.2}); the oldest necessary order counted ({worst:.0} h) and the picture still fit at {next} ({next_ms:.0} ms an hour against {now_ms:.0}){}",
                    sit.name(),
                    if rates_known { "" } else { "; verified/decided rates UNKNOWN: two tolerances of evidence" });
                return Some(self.change(next, row(next, why, ev)));
            }
            self.hold(b, sit, &format!("clearing at {held}, but the worst ages measured would not fit at {next} ({next_ms:.0} ms an hour)"), ev);
            return None;
        }
        let why = format!("speed {held} ({}): evidence {span:.0} of {need:.0} game hours, order margin {dm:.2} +- {dse:.2}, clearing margin {um:.2} +- {use_:.2}", sit.name());
        self.hold(b, sit, &why, ev);
        None
    }

    /// How the core has looked at the game since the speed last changed: the gap now and what
    /// the decisions pending tolerate, the judgements, the hours they span, the longest gap and
    /// the share of game hours looked at.
    fn judged_json(&self, gap: Option<GameHour>, need: Option<GameHour>, hour: GameHour) -> Value {
        let hours = self.judged_from.map_or(0, |f| hour - f);
        json!({"gap_h": gap, "need_h": need, "rows": self.judged_rows, "hours": hours, "max_gap_h": self.max_gap_h,
            "hours_judged_pct": (hours > 0).then(|| (100.0 * self.judged_rows as f64 / hours as f64).min(100.0))})
    }

    fn change(&mut self, to: u8, row: Value) -> Value {
        self.held = Some(to);
        self.samples.clear();
        self.judged_rows = 0;
        self.judged_from = None;
        self.max_gap_h = 0;
        self.changes += 1;
        self.last_hold.clear();
        row
    }

    /// An evaluation that keeps the speed: its reason, and at most once a game day a
    /// `speed_hold` row with its numbers on stderr (a bed shows why the speed stayed).
    fn hold(&mut self, b: &Backlog, sit: Situation, why: &str, ev: Value) {
        why.clone_into(&mut self.last_hold);
        if self.last_hold_hour.is_some_and(|h| b.hour - h < super::DAY) {
            return;
        }
        self.last_hold_hour = Some(b.hour);
        let row = json!({"by": "plan_speed:backlog", "kind": "speed_hold", "hour": b.hour, "speed": self.held,
            "why": why, "situation": sit.name(), "inputs": b.json(), "evidence": ev});
        eprintln!("[speed_hold] {row}");
        self.last_hold_row = Some(row);
    }
}

/// THE GAME'S OWN WAIT PER GAME HOUR at each speed, in wall ms: `NGame.GAME_SPEED_SECONDS` of
/// the defines texts in load order (the last assignment wins; 1.20.3: 2.0, 0.5, 0.2, 0.1, 0.0:
/// at 4 the game waits 0.1 s an hour, 5 is unbound). None when not declared. Pure.
pub fn game_speed_wait_ms(defines: &[String]) -> Option<[f64; 5]> {
    let mut found = None;
    for text in defines {
        for line in text.lines() {
            let line = line.split("--").next().unwrap_or("");
            let Some(rest) = line.split_once("GAME_SPEED_SECONDS").map(|(_, r)| r) else {
                continue;
            };
            let Some(inner) = rest
                .split_once('{')
                .and_then(|(_, r)| r.split_once('}'))
                .map(|(i, _)| i)
            else {
                continue;
            };
            let v: Vec<f64> = inner
                .split(',')
                .filter_map(|x| x.trim().parse().ok())
                .collect();
            if let Ok(a) = <[f64; 5]>::try_from(v.as_slice()) {
                found = Some(a.map(|x| x * 1000.0));
            }
        }
    }
    found
}

/// The loaded game's speed waits: its executable from the run's session.json, its content (the
/// install or the merged mod view), the defines in file order; cached per executable. None on
/// any read that fails (UNKNOWN: the rule then scales by this Mac's measured day lengths).
fn game_wait_of_run(state: &State) -> Option<[f64; 5]> {
    type Seen = std::collections::HashMap<String, Option<[f64; 5]>>;
    static SEEN: std::sync::OnceLock<std::sync::Mutex<Seen>> = std::sync::OnceLock::new();
    let dir = state.issues.run_dir()?;
    let session: Value =
        serde_json::from_slice(&std::fs::read(dir.join("session.json")).ok()?).ok()?;
    let exe = session["game"]["exe"].as_str()?.to_string();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(w) = seen.lock().ok()?.get(&exe) {
        return *w;
    }
    let w = defines_of(&exe).and_then(|d| game_speed_wait_ms(&d));
    if let Ok(mut s) = seen.lock() {
        s.insert(exe, w);
    }
    w
}

#[cfg(target_os = "macos")]
fn defines_of(exe: &str) -> Option<Vec<String>> {
    let dir = crate::launch::macos::game_content(exe)
        .ok()?
        .content
        .join("common/defines");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "lua"))
        .collect();
    files.sort();
    Some(
        files
            .iter()
            .filter_map(|p| std::fs::read(p).ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .collect(),
    )
}
#[cfg(not(target_os = "macos"))]
fn defines_of(_exe: &str) -> Option<Vec<String>> {
    None
}

/// The done keys of the tick's read cost at the last backlog read (cumulative ms, game hour).
const READ_MS_AT: &str = "spdb:read_ms";

/// The backlog rule's memory in the tick path (one game per server).
#[cfg(not(test))]
static BACKLOG: std::sync::Mutex<Option<BacklogRule>> = std::sync::Mutex::new(None);

#[cfg(not(test))]
fn with_backlog<T>(f: impl FnOnce(&mut BacklogRule) -> T) -> T {
    let mut guard = BACKLOG.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(BacklogRule::default))
}

// tests run in parallel threads: each test thread keeps its own rule memory
#[cfg(test)]
thread_local! {
    static BACKLOG_T: std::cell::RefCell<BacklogRule> = std::cell::RefCell::new(BacklogRule::default());
}
#[cfg(test)]
fn with_backlog<T>(f: impl FnOnce(&mut BacklogRule) -> T) -> T {
    BACKLOG_T.with(|r| f(&mut r.borrow_mut()))
}

/// The done key of the hour a due-row cut streak began (the tick's oldest necessary work).
const DUE_SINCE: &str = "spdb:due_since";
/// The done key of the backlog rule's last read (game hour).
const BACKLOG_READ: &str = "spdb:read";

/// THE TICK PATH'S BACKLOG (the executor core off: the tick sends its orders itself and waits for
/// each, so its backlog is the work it left due): the oldest necessary work is the age of the
/// streak of ticks that ended at their budget with due rows not reached (DUE_CUT); the picture is
/// as old as the last cadence run lasted (tick_cadence::last_run_hours), else the game hours since
/// this rule's last read; a decision cycle must fit the tolerance of what it decides (army orders
/// while fighting, the economy's otherwise: exec_loop::post_tolerance). Orders verified and decided
/// per hour are UNKNOWN here (named; they ask for more evidence before a step up).
fn backlog_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // the session start: which source sets the range, and the plan values it overtakes
    if let Some(row) = with_backlog(|rule| rule.authority_once(plan)) {
        eprintln!("[speed_authority] {row}");
        super::plan_manage::note(state, "speed_authority", row.to_string());
    }
    let Ok(overview) = tools.call("hoi4_overview", &json!({})) else {
        return Ok(None);
    };
    let speed = overview["speed"]
        .as_i64()
        .map(|s| (s + 1).clamp(1, GAME_TOP as i64) as u8);
    let paused = overview["paused"].as_bool().unwrap_or(false);
    let real = real_ms();
    if let Some(s) = speed {
        learn_day(state, i64::from(s), !paused, now, real);
    }
    let wars = tools.call("hoi4_wars", &json!({})).ok();
    let stats = tools.call("hoi4_war_stats", &json!({})).ok();
    let reason = wars
        .as_ref()
        .and_then(|w| war_reason(state, plan, w, stats.as_ref(), now));
    let at_war = wars.as_ref().map(|w| !enemies_at_war(w).is_empty());
    let fighting = wars.as_ref().map(|_| reason.is_some());
    let tolerance = if fighting == Some(true) {
        crate::exec_loop::post_tolerance("hoi4_army_move").1
    } else {
        crate::exec_loop::POST_TOLERANCE_OTHER.0
    };
    // read again within half the tolerance (two reads inside one tolerance)
    state.skip(now, "spd", "x", (tolerance / 2).max(1));
    let due_cut = state
        .done
        .get(DUE_CUT)
        .is_some_and(|at| now.saturating_sub(*at) < tolerance);
    let oldest = if due_cut {
        now - *state.done.entry(DUE_SINCE.into()).or_insert(now)
    } else {
        state.done.remove(DUE_SINCE);
        0
    };
    let gap = state
        .done
        .insert(BACKLOG_READ.into(), now)
        .map(|at| (now - at) as f64);
    let picture = crate::tick_cadence::last_run_hours()
        .map(|h| h as f64)
        .or(gap);
    let starved = super::starved_lanes(state, now);
    // our reads' wall per game hour since the last read (the tick's cumulative read cost)
    let read_ms = super::tick_cost()["reads"]["ms"].as_f64().map(|m| m as i64);
    let read_ms_per_h = match (read_ms, state.done.get(READ_MS_AT).copied(), gap) {
        (Some(m), Some(m0), Some(g)) if g > 0.0 && m >= m0 => Some((m - m0) as f64 / g),
        _ => None,
    };
    if let Some(m) = read_ms {
        state.done.insert(READ_MS_AT.into(), m);
    }
    let game_wait = game_wait_of_run(state);
    let b = Backlog {
        hour: now,
        speed,
        paused,
        at_war,
        fighting,
        oldest_necessary_h: Some(oldest),
        tolerance_h: Some(tolerance),
        picture_age_h: picture,
        cycle_h: Some(tolerance as f64),
        pending: [0, usize::from(due_cut), starved],
        verified_per_h: None,
        decided_per_h: None,
        stale_necessary: 0,
        hour_ms: speed.map(|s| day_ms(state, i64::from(s)) / 24.0),
        read_ms_per_h,
    };
    let owned = clock_owned(plan);
    let (ceiling, conflict) = backlog_ceiling(plan, at_war.unwrap_or(true));
    let (row, held, hold) = with_backlog(|rule| {
        rule.game_wait_ms = game_wait;
        let row = rule.judge(&b, ceiling, owned);
        (row, rule.held, rule.last_hold.clone())
    });
    let Some(mut row) = row else {
        // the rule's own `speed_hold` row is on stderr (once a game day); the note keeps the reason
        if !hold.is_empty()
            && super::plan_manage::note_of(state, "speed_hold") != Some(hold.as_str())
        {
            super::plan_manage::note(state, "speed_hold", hold);
        }
        return Ok(None);
    };
    row["clock"] = json!(if owned { "ours" } else { "not_ours" });
    row["plan_conflict"] = json!(conflict);
    let mut line = row.to_string();
    if let (true, Some(to), Some(now_speed), false) = (owned, held, speed, paused) {
        if to != now_speed {
            let (ok, why) =
                state.act(tools, lease, "hoi4_time", json!({"speed": to - 1}), "spd")?;
            let _ = state.round.worked();
            row["verdict"] = json!({"ok": ok, "why": why});
            line = row.to_string();
        }
    }
    eprintln!("[speed_choice] {line}");
    super::plan_manage::note(state, RULE, line.clone());
    Ok(Some(line))
}

/// Whether the backlog rule is on: the plan's `speed.rule` "backlog", or the session's setting
/// HOI4_SPEED_RULE=backlog (a session whose approved plan predates the key); the plan's "weight"
/// keeps the weight rule whatever the session says.
pub fn backlog_on(plan: &Value) -> bool {
    backlog_source(plan).is_some()
}

#[cfg(not(test))]
fn session_backlog() -> bool {
    std::env::var("HOI4_SPEED_RULE").is_ok_and(|v| v == "backlog")
}
// tests set the session per test thread (the process environment is shared between threads)
#[cfg(test)]
thread_local! {
    static SESSION_RULE_T: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
fn session_backlog() -> bool {
    SESSION_RULE_T.with(|c| c.get())
}
#[cfg(test)]
pub(crate) fn set_session_backlog(on: bool) {
    SESSION_RULE_T.with(|c| c.set(on));
}

// (the test clock sits here, after the rule's code: scripts/hoi4facts/plan_keys.py reads the
// code above the first test attribute)
#[cfg(test)]
thread_local! {
    static REAL: std::cell::Cell<i64> = const { std::cell::Cell::new(1_000_000) };
}
#[cfg(test)]
fn real_secs() -> i64 {
    // the tick-level gate's simulated wall clock, when it runs one
    super::sim_wall_now().map_or_else(|| REAL.with(|r| r.get()), |s| 1_000_000 + s as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// t1939l: from three days before a dated declaration until it is out, the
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

    /// J2e (run c9q-J2e-leg-v3): at war with FRA and ENG since the save, the rule set
    /// speed 3 on 1940.04.03 with Denmark's and Norway's date (04.09) six days off; the steps
    /// before had kept the executor 46, 38 and 27 s at 5.5 s a game day (spdw:dayms:3 5485), and
    /// the next step's 61 s ran to 04.15. The lead is the longest step's span: war work already.
    #[test]
    fn j2e_a_dated_declaration_is_war_work_one_longest_step_ahead() {
        let plan = json!({"diplomacy": [{"action": "declare", "target": "DEN",
            "when": {"all": [{"all": ["date >= 1940.4.9", "capitulated:POL"]}]}}]});
        let start = super::super::date_hour("1940.4.1").unwrap();
        let at = super::super::date_hour("1940.4.3").unwrap() + 7;
        let mut state = State::default();
        state.done.insert("spdw:dayms:3".into(), 5485);
        let w = wars(&["FRA", "ENG"], &[]);
        assert_eq!(
            war_reason(&mut state, &plan, &w, None, at),
            None,
            "no step measured: the fixed lead"
        );
        state.round.work_day(start, 45.9);
        state.round.work_day(start + 1, 37.8);
        assert_eq!(
            war_reason(&mut state, &plan, &w, None, at).as_deref(),
            Some("the declaration on DEN is due")
        );
        assert!(declare_lead(&state) >= 8 * 24);
        // never past the cap
        state.round.work_day(start + 24, 1000.0);
        assert_eq!(declare_lead(&state), DECLARE_LEAD_MAX);
    }

    #[test]
    fn a_declaration_held_past_its_date_is_no_war_work() {
        let plan = json!({"diplomacy": [{"id": "dow_pol", "action": "declare", "target": "POL",
            "when": {"all": ["date >= 1939.9.1", "controls_state:75"]}}]});
        let at = super::super::date_hour("1939.9.5").unwrap();
        let mut state = State::default();
        let w = wars(&[], &[]);
        assert_eq!(war_reason(&mut state, &plan, &w, None, at), None);
        // found possible: the war is coming
        state.done.insert("dipready:dip:id:dow_pol".into(), at - 24);
        assert_eq!(
            war_reason(&mut state, &plan, &w, None, at).as_deref(),
            Some("the declaration on POL is due")
        );
        // before the date the lead still counts
        let mut state = State::default();
        let before = super::super::date_hour("1939.8.31").unwrap();
        assert_eq!(
            war_reason(&mut state, &plan, &w, None, before).as_deref(),
            Some("the declaration on POL is due")
        );
    }

    /// J2f (bins/v1201-c9int-zzf): the ticks before 04.03.10 kept the executor
    /// 43.8, 43.0, 28.2 and 19.6 s (native.stderr [step]) while their taken orders summed to
    /// about 20 s; at 04.03.10 the rule went to speed 3 for 'heavy peace work' and the next tick
    /// ran to 04.12.09 over Denmark's day (04.09). The lead is the whole tick: 43.8 s is 8 game
    /// days at speed 3 (spdw:dayms:3 5446), so 04.03.10 is war work.
    #[test]
    fn j2f_the_declarations_lead_is_the_whole_tick() {
        let plan = json!({"diplomacy": [{"action": "declare", "target": "DEN",
            "when": {"all": [{"all": ["date >= 1940.4.9", "capitulated:POL"]}]}}]});
        let start = super::super::date_hour("1940.4.1").unwrap() + 1;
        let at = super::super::date_hour("1940.4.3").unwrap() + 10;
        let mut state = State::default();
        state.done.insert("spdw:dayms:3".into(), 5446);
        state.round.work_day(start, 19.0);
        let w = wars(&["FRA", "ENG"], &[]);
        for (h, secs) in [
            (0, 43.797),
            (0, 43.038),
            (0, 28.151),
            (36, 19.586),
            (57, 10.662),
        ] {
            state.round.step_took(start + h, secs);
        }
        state.last_hour = at;
        assert_eq!(
            war_reason(&mut state, &plan, &w, None, at).as_deref(),
            Some("the declaration on DEN is due")
        );
        assert_eq!(declare_lead(&state), 194);
    }

    /// the step of 04.02.13 kept the executor 61 s, 11 game days at speed 3
    /// (spdw:dayms:3 5485): the rule asks for the lower speed and says why; a 2-second step
    /// leaves the phase's speed.
    #[test]
    fn j2e_a_step_spanning_more_than_a_game_day_lowers_the_speed() {
        let mut state = State::default();
        state.done.insert("spdw:dayms:3".into(), 5485);
        let start = super::super::date_hour("1940.4.2").unwrap();
        state.round.work_day(start, 2.0);
        let at = start + 11;
        assert_eq!(span_bound(&state, &json!({}), 3, "peace", at), (3, None));
        state.round.work_day(start, 61.4);
        // in peace never under 3 (the owner, S1936: "2 speed should not be even used before
        // ww2"); at war the bound lowers
        assert_eq!(span_bound(&state, &json!({}), 3, "peace", at), (3, None));
        let (speed, why) = span_bound(&state, &json!({}), 3, "war", at);
        assert_eq!(speed, 1);
        assert!(why.unwrap().contains("spans 269 game hours at speed 3"));
        // the plan's floor; the wait phase's minor picks; a step older than SPAN_DAYS
        assert_eq!(
            span_bound(&state, &json!({"speed": {"floor": 3}}), 3, "peace", at).0,
            3
        );
        assert_eq!(span_bound(&state, &json!({}), 4, "wait", at).0, 4);
        assert_eq!(span_bound(&state, &json!({}), 3, "peace", at + 5 * 24).0, 3);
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

    /// FT row 4 (c9q-S1936: paused at the 1945.09.01 autosave, 6 h 30 min, nothing resumed):
    /// a pause nobody marked is resumed after its grace; a marked one stands.
    #[test]
    fn s1936_a_pause_nobody_marked_is_resumed_after_its_grace() {
        // not alone (multiplayer, a host): any pause stands, whatever its length
        let shared = json!({"operations": [{"id": "op_low", "enemies": ["HOL"]}]});
        let tools = Game::new(2, true, wars(&[], &[]));
        let mut st = State::default();
        set_real(4_000_000);
        assert!(step(&mut st, &tools, &shared, "l", 1000).unwrap().is_none());
        set_real(4_000_000 + 10 * PAUSE_GRACE);
        st.unskip("spd", "x");
        assert!(step(&mut st, &tools, &shared, "l", 1000).unwrap().is_none());
        assert!(
            tools.sent.borrow().is_empty(),
            "a pause is undone only when the agent is alone"
        );
        // alone but the clock is not ours (speed.owner none): nothing is written either
        let not_ours = json!({"speed": {"alone": true, "owner": "none"}});
        assert!(!clock_owned(&not_ours) && clock_owned(&json!({"speed": {"alone": true}})));
        let mut st = State::default();
        set_real(4_500_000);
        assert!(step(&mut st, &tools, &not_ours, "l", 1000)
            .unwrap()
            .is_none());
        set_real(4_500_000 + 10 * PAUSE_GRACE);
        st.unskip("spd", "x");
        assert!(step(&mut st, &tools, &not_ours, "l", 1000)
            .unwrap()
            .is_none());
        assert!(
            tools.sent.borrow().is_empty(),
            "speed.owner none writes no clock"
        );
        let plan =
            json!({"speed": {"alone": true}, "operations": [{"id": "op_low", "enemies": ["HOL"]}]});
        let tools = Game::new(2, true, wars(&[], &[]));
        let mut st = State::default();
        set_real(5_000_000);
        assert!(step(&mut st, &tools, &plan, "l", 1000).unwrap().is_none());
        set_real(5_000_000 + PAUSE_GRACE - 1);
        st.unskip("spd", "x");
        assert!(step(&mut st, &tools, &plan, "l", 1000).unwrap().is_none());
        assert!(tools.sent.borrow().is_empty());
        set_real(5_000_000 + PAUSE_GRACE + 1);
        st.unskip("spd", "x");
        let out = step(&mut st, &tools, &plan, "l", 1000).unwrap().unwrap();
        assert!(out.contains("resumed: true"), "{out}");
        assert_eq!(tools.sent.borrow()[0]["paused"], json!(false));
        // the owner's marker: it stands
        let held = json!({"speed": {"alone": true, "hold_pause": true}});
        let tools = Game::new(2, true, wars(&[], &[]));
        let mut st = State::default();
        set_real(6_000_000);
        assert!(step(&mut st, &tools, &held, "l", 1000).unwrap().is_none());
        set_real(6_000_000 + 10 * PAUSE_GRACE);
        st.unskip("spd", "x");
        assert!(step(&mut st, &tools, &held, "l", 1000).unwrap().is_none());
        assert!(tools.sent.borrow().is_empty());
        set_real(1_000_000);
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

    fn calm(heavy_sustained: bool, far_ok: bool, far_exit: bool, dwell_over: bool) -> Calm {
        Calm {
            heavy_sustained,
            far_ok,
            far_exit,
            dwell_over,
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
        // heavy work under way keeps 3; heavy work arriving takes 3 from 4 at once, dwell or not
        assert_eq!(
            next_phase(Some("peace"), false, calm(true, false, true, true)),
            "peace"
        );
        assert_eq!(
            next_phase(Some("wait"), false, calm(true, false, true, false)),
            "peace"
        );
        // 4 steps up to 5 only after its dwell
        assert_eq!(
            next_phase(Some("wait"), false, calm(false, true, false, false)),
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

    /// Lane `lane` acted at `at` with an order the game took: a window job of 20 s for the
    /// production, construction and template lanes of these tests (heavy at 4 and at 5), a pick
    /// of 0.5 s otherwise (the weight is the executor's time, see plan_run.rs HEAVY_GAME_DAYS).
    fn did(st: &mut State, lane: &str, at: GameHour) {
        let secs = if ["production", "construction", "templates"].contains(&lane) {
            20.0
        } else {
            0.5
        };
        st.round.order_took(secs);
        st.round.lane_acted(at);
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
                0 => st.round.lane_acted(at),
                // a heavy lane's turn that sent nothing ("not sent unchanged", "not started yet")
                1 => st.round.lane_acted(at),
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
                did(&mut busy, "production", at);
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
        st.sched.omissions = 2;
        let t0 = 1000 * 365 * DAY;
        set_real(0);
        step(&mut st, &tools, &alone, "l", t0).unwrap();
        // a quiet month later the same two rows, nothing changed: 5
        set_real(10_000);
        let out = step(&mut st, &tools, &alone, "l", t0 + 30 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 3 -> 5"), "{out}");
        // the rows unchanged: 5 holds
        assert!(step(&mut st, &tools, &alone, "l", t0 + 31 * DAY)
            .unwrap()
            .is_none());
        // the game's inputs moved (an alert lit): the open rows are new work, 4 at once
        st.inputs_changed();
        let out = step(&mut st, &tools, &alone, "l", t0 + 32 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 5 -> 4"), "{out}");
    }

    #[test]
    fn speed_five_runs_through_minor_picks_and_ends_for_heavy_work_or_a_human() {
        // "yes, speed 5 can run through minor picks"
        const DAY: GameHour = 24;
        let t0 = 1000 * 365 * DAY;
        let run = |plan: &Value| {
            let tools = calm_game();
            let mut st = State::default();
            set_real(0);
            step(&mut st, &tools, plan, "l", t0).unwrap();
            set_real(10_000);
            let out = step(&mut st, &tools, plan, "l", t0 + 30 * DAY).unwrap();
            (st, tools, out)
        };
        // a human may be present (no `speed.alone`): 4, never 5
        let (_, _, out) = run(&json!({}));
        assert!(out.unwrap().contains("speed 3 -> 4"));
        // alone, the start's heavy work over: 5
        let alone = json!({"speed": {"alone": true}});
        let (mut st, tools, out) = run(&alone);
        let out = out.unwrap();
        assert!(
            out.contains("speed 3 -> 5") && out.contains("minor picks are done at 5"),
            "{out}"
        );
        // a month of minor picks (research, focus, power, a decision): done at 5, no change
        for day in 31..61 {
            set_real(10_000 + day * 10);
            let lane = ["research", "focus", "politics", "decisions"][(day % 4) as usize];
            did(&mut st, lane, t0 + day * DAY);
            assert!(step(&mut st, &tools, &alone, "l", t0 + day * DAY)
                .unwrap()
                .is_none());
        }
        // a heavy order the game took: 4 at once
        did(&mut st, "production", t0 + 61 * DAY);
        let out = step(&mut st, &tools, &alone, "l", t0 + 61 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 5 -> 4"), "{out}");
        // heavy orders more often than once a dwell over the last two (61, 66, 76): 4, no 5
        set_real(100_000);
        for day in [66, 76] {
            did(&mut st, "construction", t0 + day * DAY);
        }
        assert!(step(&mut st, &tools, &alone, "l", t0 + 83 * DAY)
            .unwrap()
            .is_none());
        assert!(st.done.contains_key("spd:phase:wait"));
        // a refused heavy order does not end 5
        let (mut st, tools, _) = run(&alone);
        st.round.lane_acted(t0 + 31 * DAY);
        assert!(step(&mut st, &tools, &alone, "l", t0 + 31 * DAY)
            .unwrap()
            .is_none());
        // a human seen: 5 ends, and never again in this run
        st.done.insert("spdw:human_seen".into(), t0);
        let out = step(&mut st, &tools, &alone, "l", t0 + 32 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 5 -> 4"), "{out}");
        set_real(1_000_000);
        assert!(step(&mut st, &tools, &alone, "l", t0 + 90 * DAY)
            .unwrap()
            .is_none());
        assert!(!st.done.contains_key("spd:phase:far"));
    }

    /// S1936: starved lanes no
    /// longer hold 3 ('50 lanes starved' all peace); a tick that ended at its budget with due rows
    /// not reached does, for a game day.
    #[test]
    fn only_a_tick_cut_with_due_work_holds_three_not_starved_lanes() {
        const DAY: GameHour = 24;
        let alone = json!({"speed": {"alone": true}});
        let t0 = 1000 * 365 * DAY;
        let tools = calm_game();
        let mut st = State::default();
        set_real(0);
        step(&mut st, &tools, &alone, "l", t0).unwrap();
        set_real(10_000);
        let out = step(&mut st, &tools, &alone, "l", t0 + 30 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 3 -> 5"), "{out}");
        // the trade lane, seen 31 days ago, never turned: starved, and 5 holds
        st.sched.pass_names.insert("trade");
        st.sched.fair_seen.insert("trade", t0);
        assert!(step(&mut st, &tools, &alone, "l", t0 + 31 * DAY)
            .unwrap()
            .is_none());
        assert!(st.done.contains_key("spd:phase:far"));
        // a tick ended at its budget with due rows not reached: 3 at once
        st.done.insert(DUE_CUT.into(), t0 + 32 * DAY);
        let out = step(&mut st, &tools, &alone, "l", t0 + 32 * DAY + 6)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 5 -> 3"), "{out}");
        // a day later, nothing due unfinished: faster again after the dwell
        set_real(1_000_000);
        let out = step(&mut st, &tools, &alone, "l", t0 + 60 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 3 -> "), "{out}");
    }

    #[test]
    fn a_dated_declaration_ends_speed_five_as_war_work() {
        const DAY: GameHour = 24;
        let plan = json!({"speed": {"alone": true}, "diplomacy": [
            {"action": "declare", "target": "HOL", "when": "date >= 1936.3.1"}]});
        let day = super::super::date_hour("1936.3.1").unwrap();
        let t0 = day - 55 * DAY;
        let tools = calm_game();
        let mut st = State::default();
        set_real(0);
        step(&mut st, &tools, &plan, "l", t0).unwrap();
        set_real(10_000);
        let out = step(&mut st, &tools, &plan, "l", t0 + 30 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 3 -> 5"), "{out}");
        // three days before the declaration's date: war work, 2 at once
        let out = step(&mut st, &tools, &plan, "l", day - 2 * DAY)
            .unwrap()
            .unwrap();
        assert!(out.contains("speed 5 -> 2"), "{out}");
    }

    #[test]
    fn a_light_load_runs_faster_a_heavy_load_stays_at_three_even_with_only_minor_work() {
        const DAY: GameHour = 24;
        let alone = json!({"speed": {"alone": true}});
        let t0 = 1000 * 365 * DAY;
        // LIGHT: a few one-second picks a month (a small or isolated country)
        let tools = calm_game();
        let mut light = State::default();
        light.round.cost(t0 - 40 * DAY, 0.02);
        set_real(0);
        step(&mut light, &tools, &alone, "l", t0).unwrap();
        set_real(10_000);
        let out = step(&mut light, &tools, &alone, "l", t0 + 30 * DAY)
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

    /// bu193fa's measured fortnights (acted-tick seconds a game day) against its measured day
    /// at 4 (3464 ms): 1.98-3.18 s keep up at 4, the first fortnight's 4.26 s does not.
    #[test]
    fn speed_four_is_light_while_the_work_of_a_day_fits_in_a_day_at_four() {
        const DAY: GameHour = 24;
        let t0 = 1000 * 365 * DAY;
        for (per_day, light) in [(1.98, true), (2.96, true), (3.18, true), (4.26, false)] {
            let mut st = State::default();
            st.done.insert("spdw:dayms:4".into(), 3464);
            st.round.cost(t0, per_day * 14.0);
            assert_eq!(
                light_at(&st, 4, t0 + DAY, LOAD_WINDOW),
                light,
                "{per_day} s a game day"
            );
        }
    }

    /// bu193fa's quiet fortnights (0.34, 0.91, 1.31 s a game day) fit in days at 5 (1340 ms);
    /// a busy one (2.24 s) does not; a busy fortnight two months ago no longer bars 5.
    #[test]
    fn speed_five_reads_the_last_fortnight() {
        const DAY: GameHour = 24;
        let t0 = 1000 * 365 * DAY;
        for (per_day, light) in [(0.34, true), (0.91, true), (1.31, true), (2.24, false)] {
            let mut st = State::default();
            st.done.insert("spdw:dayms:5".into(), 1340);
            st.round.cost(t0 - 40 * DAY, 60.0);
            st.round.cost(t0, per_day * 14.0);
            assert_eq!(
                light_at(&st, 5, t0 + DAY, LOAD_WINDOW),
                light,
                "{per_day} s a game day"
            );
        }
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
    fn a_quiet_stretch_reaches_five_after_many_changes_and_heavy_work_drops_at_once() {
        // no yearly count of changes; a chosen speed holds its dwell, heavy work
        // arriving takes 3 at once, a quiet stretch after a busy spring still reaches 5
        const DAY: GameHour = 24;
        let plan = json!({"speed": {"alone": true}});
        let tools = calm_game();
        let mut st = State::default();
        let t0 = 1000 * 365 * DAY;
        set_real(0);
        step(&mut st, &tools, &plan, "l", t0).unwrap();
        let mut changes = 0;
        let mut real = 0;
        // eight bursts of heavy work a month apart: 3 and 4 alternate, each held its dwell
        for burst in 0..8 {
            let at = 30 * DAY * burst;
            for day in 0..30 {
                real += 100;
                set_real(real);
                if day < 3 {
                    did(&mut st, "construction", t0 + at + day * DAY);
                }
                if step(&mut st, &tools, &plan, "l", t0 + at + day * DAY)
                    .unwrap()
                    .is_some()
                {
                    changes += 1;
                }
            }
        }
        assert!(changes >= 8, "{changes}");
        // then a quiet half-year with minor picks only: 5 comes and holds
        let quiet = t0 + 240 * DAY;
        let mut five = None;
        for day in 0..180 {
            real += 100;
            set_real(real);
            if day % 10 == 0 {
                did(&mut st, "focus", quiet + day * DAY);
            }
            if let Some(out) = step(&mut st, &tools, &plan, "l", quiet + day * DAY).unwrap() {
                if out.contains("-> 5") {
                    five.get_or_insert(day);
                }
            }
        }
        assert!(five.is_some_and(|d| d < 60), "{five:?}");
        assert!(st.done.contains_key("spd:phase:far"));
    }

    #[test]
    fn a_mid_weight_order_ends_five_only_after_its_dwell() {
        // 5 s of executor time: heavy at 5 (a game day 1.34 s), minor at 4 (2.74 s)
        const DAY: GameHour = 24;
        let plan = json!({"speed": {"alone": true}});
        let tools = calm_game();
        let mut st = State::default();
        let t0 = 1000 * 365 * DAY;
        let mut real = 0;
        let mut at5 = None;
        for day in 0..120 {
            real += 100;
            set_real(real);
            if step(&mut st, &tools, &plan, "l", t0 + day * DAY)
                .unwrap()
                .is_some()
                && st.done.contains_key("spd:phase:far")
            {
                at5 = Some(day);
                break;
            }
        }
        let at5 = at5.expect("5 reached in a quiet stretch");
        // two days into 5: a mid-weight order is done at 5
        let d = at5 + 2;
        st.round.order_took(5.0);
        st.round.lane_acted(t0 + d * DAY);
        set_real(real + 50);
        step(&mut st, &tools, &plan, "l", t0 + d * DAY).unwrap();
        assert!(st.done.contains_key("spd:phase:far"));
        // after the dwell another one ends 5
        let d = at5 + 20;
        st.round.order_took(5.0);
        st.round.lane_acted(t0 + d * DAY);
        set_real(real + 500);
        let out = step(&mut st, &tools, &plan, "l", t0 + d * DAY).unwrap();
        assert!(out.is_some_and(|o| o.contains("5 -> 4")));
        // a window job (20 s, heavy at 4) ends a fresh 5 at once: see
        // speed_five_runs_through_minor_picks_and_ends_for_heavy_work_or_a_human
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
        // S1936: the phase's remembered speed 2 (internal 1, the 01.01 span
        // bound's) while the rule now wants 3 (internal 2): it raises, never restores the 2
        assert_eq!(
            decide(1, false, 2, Some(1), false, Some((1, true))),
            Decision::Set(2)
        );
        // raised to 3 by the run's own player: adopted, not put back to 2
        assert_eq!(
            decide(2, false, 2, Some(1), false, Some((1, true))),
            Decision::Holds
        );
        assert_eq!(
            decide(2, false, 2, Some(1), false, Some((1, false))),
            Decision::Holds
        );
    }

    // ---- the backlog rule (speed.rule "backlog") ----

    /// A measurement at `speed` with the oldest necessary order `oldest` h old against a
    /// tolerance `tol`, the picture `pic` h old (cycle = tol), at war and fighting as given; the
    /// hour's wall length is this Mac's measured one at that speed.
    fn bl(
        hour: GameHour,
        speed: u8,
        oldest: GameHour,
        tol: GameHour,
        pic: f64,
        fighting: bool,
    ) -> Backlog {
        Backlog {
            hour,
            speed: Some(speed),
            paused: false,
            at_war: Some(fighting),
            fighting: Some(fighting),
            oldest_necessary_h: Some(oldest),
            tolerance_h: Some(tol),
            picture_age_h: Some(pic),
            cycle_h: Some(tol as f64),
            pending: [usize::from(oldest > 0), 0, 0],
            verified_per_h: Some(1.0),
            decided_per_h: Some(1.0),
            stale_necessary: 0,
            hour_ms: Some(DAY_MS_DEFAULT[(speed - 1) as usize] as f64 / 24.0),
            read_ms_per_h: None,
        }
    }

    /// Drives the rule hour by hour; the game takes every change at once (the clock is ours).
    /// `at(hour, speed)` is the measurement the game gives at that speed. Returns the rows.
    fn drive(
        rule: &mut BacklogRule,
        hours: std::ops::Range<GameHour>,
        ceiling: u8,
        at: impl Fn(GameHour, u8) -> Backlog,
    ) -> Vec<Value> {
        let mut speed = rule.held.unwrap_or(3);
        let mut rows = Vec::new();
        for h in hours {
            if let Some(r) = rule.judge(&at(h, speed), ceiling, true) {
                speed = r["to"].as_u64().unwrap() as u8;
                rows.push(r);
            }
        }
        rows
    }

    /// The owner: speed 5 as much as circumstances allow. A backlog that clears at 3
    /// (orders verified within the hour, the picture an hour old, army tolerance 6 h) rises a step
    /// at a time to 5 and stays there; each change is a row with its numbers.
    #[test]
    fn a_clearing_backlog_rises_step_by_step_to_five_and_stays() {
        let mut rule = BacklogRule {
            held: Some(3),
            ..Default::default()
        };
        let rows = drive(&mut rule, 0..200, GAME_TOP, |h, s| {
            bl(h, s, 1, 6, 1.0, false)
        });
        let steps: Vec<(u64, u64)> = rows
            .iter()
            .map(|r| (r["from"].as_u64().unwrap(), r["to"].as_u64().unwrap()))
            .collect();
        assert_eq!(steps, vec![(3, 4), (4, 5)], "{rows:#?}");
        assert_eq!(rule.held, Some(5));
        let r = &rows[0];
        assert_eq!(r["by"], "plan_speed:backlog");
        assert!(r["evidence"]["span_h"].as_f64().unwrap() >= 6.0, "{r}");
        assert!(
            r["inputs"]["oldest_necessary_h"].is_number()
                && r["why"].as_str().unwrap().contains("cleared"),
            "{r}"
        );
    }

    /// Orders not getting through (the oldest necessary order twice its tolerance) step the speed
    /// down one step per tolerance of evidence, and in peace never below 3.
    #[test]
    fn necessary_orders_not_getting_through_step_down_to_three_in_peace_never_lower() {
        let mut rule = BacklogRule {
            held: Some(5),
            ..Default::default()
        };
        let rows = drive(&mut rule, 0..300, GAME_TOP, |h, s| {
            bl(h, s, 12, 6, 1.0, false)
        });
        let steps: Vec<(u64, u64)> = rows
            .iter()
            .map(|r| (r["from"].as_u64().unwrap(), r["to"].as_u64().unwrap()))
            .collect();
        assert_eq!(steps, vec![(5, 4), (4, 3)], "{rows:#?}");
        assert!(rule.last_hold.contains("floor 3"), "{}", rule.last_hold);
    }

    /// At war and fighting with execution trouble the rule may take 2; when the trouble clears it
    /// rises again, and when the fighting ends speed 2 is left at once.
    #[test]
    fn speed_two_only_at_war_with_trouble_and_up_again_as_soon_as_it_clears() {
        let mut rule = BacklogRule {
            held: Some(3),
            ..Default::default()
        };
        let rows = drive(&mut rule, 0..40, GAME_TOP, |h, s| bl(h, s, 9, 6, 1.0, true));
        assert_eq!(rule.held, Some(2), "{rows:#?}");
        assert!(rows.last().unwrap()["inputs"]["fighting"] == json!(true));
        // the trouble clears: up again within the evidence the measurements ask for
        let rows = drive(&mut rule, 40..80, GAME_TOP, |h, s| {
            bl(h, s, 1, 6, 1.0, true)
        });
        assert!(rule.held >= Some(3), "{rows:#?}");
        // speed 2 again, then the fighting ends: 3 at once, with no evidence asked
        let mut rule = BacklogRule {
            held: Some(2),
            ..Default::default()
        };
        let r = rule
            .judge(&bl(100, 2, 9, 6, 1.0, false), GAME_TOP, true)
            .expect("a row");
        assert_eq!(
            (r["from"].as_u64(), r["to"].as_u64()),
            (Some(2), Some(3)),
            "{r}"
        );
    }

    /// Hysteresis from the measurements: one bad row among clear ones moves nothing, and an
    /// UNKNOWN input never moves the speed (it is named in the hold).
    #[test]
    fn one_bad_row_or_an_unknown_input_never_moves_the_speed() {
        let mut rule = BacklogRule {
            held: Some(4),
            ..Default::default()
        };
        let rows = drive(&mut rule, 0..60, GAME_TOP, |h, s| {
            bl(h, s, if h % 10 == 3 { 20 } else { 1 }, 6, 1.0, false)
        });
        assert!(rows.is_empty() && rule.held == Some(4), "{rows:#?}");
        let mut b = bl(10, 4, 20, 6, 1.0, false);
        b.oldest_necessary_h = None;
        for h in 10..40 {
            b.hour = h;
            assert!(rule.judge(&b, GAME_TOP, true).is_none());
        }
        assert!(
            rule.last_hold.contains("oldest_necessary_h"),
            "{}",
            rule.last_hold
        );
        assert_eq!(rule.held, Some(4));
    }

    /// A backlog that clears at 4 but whose worst order age would not fit at 5 (it would pass its
    /// tolerance at 5's shorter hour) stays at 4: no 4-5-4 flapping.
    #[test]
    fn no_step_up_when_the_worst_age_would_not_fit_at_the_next_speed() {
        let mut rule = BacklogRule {
            held: Some(4),
            ..Default::default()
        };
        let rows = drive(&mut rule, 0..100, GAME_TOP, |h, s| {
            bl(h, s, if s == 4 { 4 } else { 9 }, 6, 1.0, false)
        });
        assert!(rows.is_empty(), "{rows:#?}");
        assert!(
            rule.last_hold.contains("would not fit"),
            "{}",
            rule.last_hold
        );
    }

    /// The plan is the intent: speed.max, else the phase speeds it fixes, is the ceiling, and a
    /// ceiling below the owner's range is named. The approved campaign plan's speeds (peace 3,
    /// war 2) hold the rule at 3 and at 2.
    #[test]
    fn the_plans_fixed_speeds_are_the_ceiling_and_the_conflict_is_named() {
        let plan = json!({"speed": {"alone": true, "far": 3, "peace": 3, "wait": 3, "war": 2}});
        let (c, note) = backlog_ceiling(&plan, false);
        assert_eq!(c, 3);
        assert!(note.unwrap().contains("speed.peace/wait/far"));
        let (c, note) = backlog_ceiling(&plan, true);
        assert_eq!(c, 2);
        assert!(note.unwrap().contains("speed.war"));
        assert_eq!(
            backlog_ceiling(&json!({"speed": {"rule": "backlog"}}), true),
            (GAME_TOP, None)
        );
        assert_eq!(
            backlog_ceiling(&json!({"speed": {"max": 4, "war": 2}}), true).0,
            4
        );
        let mut rule = BacklogRule {
            held: Some(3),
            ..Default::default()
        };
        let rows = drive(&mut rule, 0..200, 3, |h, s| bl(h, s, 1, 6, 1.0, false));
        assert!(rows.is_empty() && rule.held == Some(3), "{rows:#?}");
    }

    /// The approved campaign plan's speeds as they stand (far 3, peace 3, wait 3, war 2, no rule).
    fn campaign_plan(owner: Option<&str>) -> Value {
        let mut plan = json!({"speed": {"alone": true, "far": 3, "peace": 3, "wait": 3, "war": 2}});
        if let Some(o) = owner {
            plan["speed"]["owner"] = json!(o);
        }
        plan
    }

    /// THE SESSION SETTING CARRIES THE OWNER'S WORD. Without it the plan's speeds apply as before
    /// (the backlog rule is off, the weight rule sets the plan's peace speed 3). With
    /// HOI4_SPEED_RULE=backlog the range is the owner's: ceiling 5 in peace and at war, the plan's
    /// fixed speeds overtaken and named in one session-start row, and a clearing backlog rises
    /// from the plan's 3 to 5. A plan that names the rule itself keeps its fixed speeds as ceiling.
    #[test]
    fn the_session_rule_carries_the_owners_range_over_the_plans_fixed_speeds() {
        let plan = campaign_plan(None);
        // without the session setting: nothing changes
        set_session_backlog(false);
        assert_eq!(backlog_source(&plan), None);
        assert!(!backlog_on(&plan) && backlog_authority(&plan).is_none());
        let tools = Game::new(3, false, json!({"wars": []}));
        let mut st = State::default();
        let out = step(&mut st, &tools, &plan, "l", 1000)
            .unwrap()
            .unwrap_or_default();
        assert!(!out.contains("plan_speed:backlog"), "{out}");
        assert!(super::super::plan_manage::note_of(&st, "speed_authority").is_none());
        assert!(
            tools.sent.borrow().iter().all(|a| a["speed"] == json!(2)),
            "{:?}",
            tools.sent.borrow()
        );

        // with the session setting: the owner's range
        set_session_backlog(true);
        assert_eq!(backlog_source(&plan), Some(RuleSource::Session));
        let (c, note) = backlog_ceiling(&plan, false);
        assert_eq!(c, GAME_TOP);
        assert!(note.unwrap().contains("far 3 / peace 3 / wait 3 / war 2"));
        assert_eq!(backlog_ceiling(&plan, true).0, GAME_TOP);
        let row = backlog_authority(&plan).unwrap();
        assert_eq!(row["kind"], json!("speed_authority"));
        assert_eq!(row["wins"], json!("session"));
        assert_eq!(
            row["inputs"]["plan"]["speed"],
            json!({"far": 3, "peace": 3, "wait": 3, "war": 2})
        );
        assert_eq!(row["inputs"]["session"]["rule"], json!("backlog"));
        assert_eq!(row["range"]["ceiling_peace"], json!(5));
        assert_eq!(row["range"]["ceiling_war"], json!(5));
        assert_eq!(row["range"]["floor"], json!(3));
        assert_eq!(row["range"]["war_floor"], json!(2));
        assert!(row["why"].as_str().unwrap().contains("owner's direction"));
        // the tick path names it once, at the session's start
        let tools = Game::new(2, false, json!({"wars": []}));
        let mut st = State::default();
        let _ = step(&mut st, &tools, &plan, "l", 2000).unwrap();
        let named = super::super::plan_manage::note_of(&st, "speed_authority")
            .unwrap()
            .to_string();
        assert!(named.contains("\"wins\":\"session\""), "{named}");
        with_backlog(|r| assert!(r.authority_named));
        assert!(with_backlog(|r| r.authority_once(&plan)).is_none());
        // and the rule rises past the plan's 3 to the owner's 5 on a clearing backlog
        let mut rule = BacklogRule {
            held: Some(3),
            ..Default::default()
        };
        let rows = drive(&mut rule, 0..200, c, |h, s| bl(h, s, 1, 6, 1.0, false));
        assert_eq!(rule.held, Some(5), "{rows:#?}");

        // a plan that names the rule keeps its own speeds as the ceiling, whatever the session
        let mut own = plan.clone();
        own["speed"]["rule"] = json!("backlog");
        assert_eq!(backlog_source(&own), Some(RuleSource::Plan));
        assert_eq!(backlog_ceiling(&own, false).0, 3);
        assert_eq!(backlog_authority(&own).unwrap()["wins"], json!("plan"));
        own["speed"]["rule"] = json!("weight");
        assert!(!backlog_on(&own));
        set_session_backlog(false);
    }

    /// MULTIPLAYER, OR A CLOCK NOT OURS (`speed.owner` "none"): with the session rule on, the rule
    /// writes no speed and no pause at any speed the game runs at, even below its floor; the row
    /// names the clock. The workload still adapts: the cadence's block slicing has no clock input.
    #[test]
    fn a_clock_not_ours_gets_no_speed_write_from_the_session_rule() {
        set_session_backlog(true);
        let plan = campaign_plan(Some("none"));
        assert_eq!(
            backlog_authority(&plan).unwrap()["inputs"]["clock"],
            json!("not_ours")
        );
        // the game runs at 2 (internal 1) in peace, then at 5, then paused
        let tools = Game::new(1, false, json!({"wars": []}));
        let mut st = State::default();
        for (i, (s, p)) in [(1, false), (1, false), (4, false), (4, true), (0, false)]
            .iter()
            .enumerate()
        {
            tools.screen(*s, *p);
            let _ = step(&mut st, &tools, &plan, "l", 3000 + 24 * i as GameHour).unwrap();
        }
        assert!(tools.sent.borrow().is_empty(), "{:?}", tools.sent.borrow());
        assert!(super::super::plan_manage::note_of(&st, "speed_authority").is_some());
        assert!(crate::tick_cadence::block_hours() >= 1);
        set_session_backlog(false);
    }

    /// Multiplayer: the clock is not ours. The rule follows the speed the game runs at, its rows
    /// are the intent, and it never asks for a floor or a ceiling change.
    #[test]
    fn a_clock_not_ours_is_followed_and_never_forced() {
        let mut rule = BacklogRule {
            held: Some(3),
            ..Default::default()
        };
        assert!(rule
            .judge(&bl(0, 1, 1, 6, 1.0, false), GAME_TOP, false)
            .is_none());
        assert_eq!(rule.held, Some(1));
        let r = rule.judge(&bl(1, 5, 1, 6, 1.0, false), 4, false);
        assert!(r.is_none() && rule.held == Some(5));
    }

    /// The game's speeds are not evenly spaced (1.20.3 defines: the game waits 0.1 s an hour at
    /// 4 and nothing at 5): the next speed's hour is its wait plus the work measured above the
    /// wait now, so at 4 measured 122 ms (100 waiting) speed 5 is predicted at 22 ms, not half.
    #[test]
    fn the_games_own_waits_come_from_its_defines_and_predict_speed_five() {
        let defines = vec![
            "NGame = {\n\tGAME_SPEED_SECONDS = { 2.0, 0.5, 0.2, 0.1, 0.0 }, -- game speeds\n}"
                .to_string(),
        ];
        let w = game_speed_wait_ms(&defines).unwrap();
        assert_eq!(w, [2000.0, 500.0, 200.0, 100.0, 0.0]);
        // a later file wins
        let mut later = defines.clone();
        later.push("NDefines.NGame.GAME_SPEED_SECONDS = { 1.0, 0.5, 0.25, 0.125, 0.0 }".into());
        assert_eq!(game_speed_wait_ms(&later).unwrap()[3], 125.0);
        assert!(game_speed_wait_ms(&["NGame = {}".to_string()]).is_none());
        let mut rule = BacklogRule {
            held: Some(4),
            game_wait_ms: Some(w),
            ..Default::default()
        };
        let mut b = bl(0, 4, 1, 6, 1.0, false);
        b.hour_ms = Some(122.0);
        rule.judge(&b, GAME_TOP, true);
        assert!((rule.hour_ms_at(5).unwrap() - 22.0).abs() < 1e-9);
        assert!((rule.hour_ms_at(3).unwrap() - 222.0).abs() < 1e-9);
    }

    /// The standing plan's first dated war (its POL row: "date >= 1939.9.1") and its operation's
    /// preparation (op_poland: "date >= 1939.7.15").
    fn plan_with_a_war_on(date: &str) -> Value {
        json!({"diplomacy": [{"id": "dip_declare_pol", "action": "declare", "target": "POL",
                "when": {"all": [format!("date >= {date}"), "wargoal_against:POL"]}}],
            "operations": [{"id": "op_poland", "enemies": ["POL"], "prepare_from": "date >= 1939.7.15"}]})
    }

    /// The war bed's plan as cut (c10 battery plan p1939s): the POL declaration has no
    /// date in its `when` (dated by the route's `expect` 1939.09.01, `latest` 1939.10.13), its
    /// theatre th_pol prepares from 1939.06.25; the USA row's war has no theatre of its own.
    fn war_bed_plan() -> Value {
        json!({"diplomacy": [
            {"id": "dip_declare_pol", "action": "declare", "target": "POL",
             "when": {"all": ["wargoal_against:POL", {"not": "at_war_with:POL"}]}, "expect": "1939.09.01", "latest": "1939.10.13"},
            {"id": "dip_declare_den", "action": "declare", "target": "DEN",
             "when": {"all": ["focus_completed:GER_operation_weserubung", "wargoal_against:DEN"]}, "expect": "1940.03.19", "latest": "1940.05.18"},
            {"id": "dip_declare_usa", "action": "declare", "target": "USA",
             "when": {"all": ["at_war_with:ENG", {"not": "at_war_with:USA"}]}, "expect": "1941.11.04", "latest": "1942.01.03"},
            {"id": "dip_invite_hun", "action": "invite_to_faction", "target": "HUN", "when": "date >= 1939.04.16"}],
          "_layout": [
            {"id": "th_pol", "enemies": ["POL"], "prepare_from": "1939.06.25", "execute": "1939.08.14"},
            {"id": "th_den_nor", "enemies": ["DEN", "NOR"], "prepare_from": "1940.01.28", "execute": "1940.03.19"}]})
    }

    /// THE WAR BED'S PLAN IS SEEN (speedrule a18ae3c2: every row said peace, war_due_h null, and
    /// the war never started): the POL war is placed on its `expect`, prepares from th_pol and
    /// ends on its `latest`; the USA war takes the plan's longest preparation (named); a
    /// declaration with no day at all makes the situation war-may-be-due, never peace.
    #[test]
    fn the_war_beds_plan_places_its_wars_and_an_undated_declaration_is_never_peace() {
        let d = |t: &str| crate::plan_predicate::date_hour(t).unwrap();
        let wars = plan_wars(&war_bed_plan());
        assert!(wars.unplaced.is_empty(), "{wars:?}");
        let pol = wars
            .wars
            .iter()
            .find(|w| w.id == "dip_declare_pol")
            .unwrap();
        assert_eq!(
            (pol.due, pol.prep_from, pol.end),
            (d("1939.9.1"), Some(d("1939.6.25")), Some(d("1939.10.13")))
        );
        assert_eq!(pol.prep_src, "th_pol");
        let usa = wars
            .wars
            .iter()
            .find(|w| w.id == "dip_declare_usa")
            .unwrap();
        assert!(
            usa.prep_src.contains("longest") && usa.prep_from.is_some(),
            "{usa:?}"
        );
        note_plan_wars(&war_bed_plan());
        let at = |h: GameHour| {
            let mut b = bl(h, 5, 0, 6, 1.0, false);
            b.at_war = Some(false);
            situation_of(&b)
        };
        // the bed's start, 1939.08.14: inside the run-up, not slipped
        let (sit, due, slipped) = at(d("1939.8.14"));
        assert_eq!((sit, slipped), (Situation::WarDue, false), "{due}");
        assert_eq!(due["row"], json!("dip_declare_pol"));
        assert_eq!(due["due_h"].as_i64(), Some(d("1939.9.1") - d("1939.8.14")));
        // past its day, not declared: slipped; past its latest: no longer due
        assert!(at(d("1939.9.7")).2);
        assert_eq!(at(d("1939.1.5")).0, Situation::Peace);
        assert_eq!(at(d("1939.11.1")).0, Situation::Peace);
        // a declaration the rule cannot place in time: war may be due, named
        note_plan_wars(
            &json!({"diplomacy": [{"id": "dip_x", "action": "declare", "target": "POL", "when": "wargoal_against:POL"}]}),
        );
        let (sit, due, _) = at(d("1939.1.5"));
        assert_eq!(sit, Situation::WarDue);
        assert_eq!(due["unplaced"], json!(["dip_x"]), "{due}");
    }

    /// THE WAR BED, REPLAYED (speedrule a18ae3c2, 1939.08.14-10.15, the rows as recorded): at
    /// peace with the POL war due 09.01, orders posted and unconfirmed (verified 0 of 4-7 decided
    /// an hour, 10-18 necessary pending, the oldest 7 h at the start growing by the hour), the
    /// picture 1 h old at 3-4 and 4-8 h at 5. The rule ran 92 % at 5 calling it peace; now the
    /// run-up counts by the hour: speed 5 is never taken, and from 09.01 the slipped declaration
    /// holds the floor until it is out.
    #[test]
    fn war_bed_rows_replayed_never_reach_five_before_the_planned_war_and_the_slip_holds_the_floor()
    {
        let d = |t: &str| crate::plan_predicate::date_hour(t).unwrap();
        note_plan_wars(&war_bed_plan());
        let start = d("1939.8.14") + 13;
        let row = move |h: GameHour, s: u8| {
            let mut b = bl(
                h,
                s,
                7 + (h - start),
                6,
                if s == 5 { 6.0 } else { 1.0 },
                false,
            );
            b.cycle_h = Some(3.0);
            b.pending = [0, 18, 7];
            b.verified_per_h = Some(0.0);
            b.decided_per_h = Some(5.0);
            b
        };
        let mut rule = BacklogRule {
            held: Some(3),
            ..Default::default()
        };
        let rows = drive(&mut rule, start..d("1939.10.13"), GAME_TOP, row);
        assert!(rows.iter().all(|r| r["to"].as_u64() < Some(5)), "{rows:#?}");
        assert_eq!(rule.held, Some(3));
        let r = rule.last_hold_row.as_ref().unwrap();
        assert_eq!(
            r["evidence"]["delay_cost"]["situation"],
            json!("war_due"),
            "{r}"
        );
        assert_eq!(
            r["evidence"]["delay_cost"]["war_due"]["row"],
            json!("dip_declare_pol"),
            "{r}"
        );
        // a clean backlog in the run-up may run at 5; the planned day passing undeclared steps it
        // down to the floor within 20 game hours and holds it there
        let clean = |h: GameHour, s: u8| {
            let mut b = bl(h, s, 1, 6, 1.0, false);
            b.cycle_h = Some(3.0);
            b
        };
        let mut rule = BacklogRule {
            held: Some(5),
            ..Default::default()
        };
        let rows = drive(&mut rule, d("1939.8.20")..d("1939.9.1"), GAME_TOP, clean);
        assert!(rows.is_empty() && rule.held == Some(5), "{rows:#?}");
        let rows = drive(
            &mut rule,
            d("1939.9.1")..d("1939.9.1") + 20,
            GAME_TOP,
            clean,
        );
        assert_eq!(
            rows.iter()
                .map(|r| r["to"].as_u64().unwrap())
                .collect::<Vec<_>>(),
            vec![4, 3],
            "{rows:#?}"
        );
        assert!(
            rows[0]["why"].as_str().unwrap().contains("dip_declare_pol"),
            "{}",
            rows[0]["why"]
        );
        let rows = drive(
            &mut rule,
            d("1939.9.1") + 20..d("1939.9.10"),
            GAME_TOP,
            clean,
        );
        assert!(rows.is_empty() && rule.held == Some(3), "{rows:#?}");
    }

    /// WAITING COUNTS AT PEACE WHEN IT GROWS (the war bed's 203 -> 771 h waits, unconfirmed,
    /// counted 0 at "peace"): necessary orders pending and the oldest outgrowing the daily tick
    /// step 5 down; one order waiting 12 h with nothing else pending keeps 5 (the peace bed).
    #[test]
    fn at_peace_a_growing_wait_steps_down_and_one_short_wait_keeps_five() {
        let d = |t: &str| crate::plan_predicate::date_hour(t).unwrap();
        note_plan_wars(&plan_with_a_war_on("1939.9.1"));
        let start = d("1939.1.5");
        let growing = move |h: GameHour, s: u8| {
            let mut b = bl(h, s, (h - start) * 2, 6, 5.0, false);
            b.cycle_h = Some(3.0);
            b.pending = [1, 10, 9];
            b
        };
        let mut rule = BacklogRule {
            held: Some(5),
            ..Default::default()
        };
        let rows = drive(&mut rule, start..start + 40, GAME_TOP, growing);
        assert_eq!(
            rows.first().map(|r| r["to"].as_u64()),
            Some(Some(4)),
            "{rows:#?}"
        );
        assert_eq!(
            rows[0]["evidence"]["delay_cost"]["situation"],
            json!("peace")
        );
        assert!(
            rows[0]["evidence"]["delay_cost"]["wait_counted_h"].as_f64() > Some(24.0),
            "{}",
            rows[0]["evidence"]
        );
        let one = |h: GameHour, s: u8| {
            let mut b = bl(h, s, if h % 24 < 12 { 0 } else { 12 }, 6, 5.0, false);
            b.cycle_h = Some(3.0);
            b.pending = [0, 0, 0];
            b
        };
        let mut rule = BacklogRule {
            held: Some(5),
            ..Default::default()
        };
        assert!(
            drive(&mut rule, start..start + 24 * 20, GAME_TOP, one).is_empty()
                && rule.held == Some(5)
        );
    }

    /// THE CORE MUST SEE THE GAME AT 5 (speedrule peace: the core judged 18 % of game hours): at
    /// peace a look every 6 game hours keeps 5 (every game day is judged), looks 30 game hours
    /// apart step it down; the row carries the gap, its need and the share of hours judged.
    #[test]
    fn speed_five_holds_only_while_the_core_looks_inside_what_the_decisions_tolerate() {
        let d = |t: &str| crate::plan_predicate::date_hour(t).unwrap();
        note_plan_wars(&plan_with_a_war_on("1939.9.1"));
        let start = d("1939.1.5");
        let look = |every: GameHour| {
            let mut rule = BacklogRule {
                held: Some(5),
                ..Default::default()
            };
            let mut rows = Vec::new();
            let mut h = start;
            while h < start + 24 * 20 {
                let mut b = bl(h, rule.held.unwrap(), 0, 24, 5.0, false);
                b.cycle_h = Some(3.0);
                b.pending = [0, 0, 0];
                rows.extend(rule.judge(&b, GAME_TOP, true));
                h += every;
            }
            (rule, rows)
        };
        let (rule, rows) = look(6);
        assert!(rows.is_empty() && rule.held == Some(5), "{rows:#?}");
        let j = &rule.last_hold_row.as_ref().unwrap()["evidence"]["judged"];
        assert_eq!(
            (j["gap_h"].as_i64(), j["need_h"].as_i64()),
            (Some(6), Some(24)),
            "{j}"
        );
        let (_, rows) = look(30);
        assert_eq!(
            rows.first().map(|r| r["to"].as_u64()),
            Some(Some(4)),
            "{rows:#?}"
        );
        assert!(
            rows[0]["why"].as_str().unwrap().contains("last look 30 h"),
            "{}",
            rows[0]["why"]
        );
    }

    /// THE PEACE BED'S ROW (1939.01.02-03.03, the one speed_choice at 5 -> 4): at
    /// peace, nothing pending, nothing dropped, one posted order awaiting its verdict 12 game
    /// hours (0.37 s of wall time at 5) against the army kind's 6, the picture 7.8 h old against a
    /// 3-hour cycle, 31 ms a game hour. A delay at peace costs only its line's output: speed 5
    /// holds for the whole 58 days, and a `speed_hold` row with its numbers is written at most
    /// once a game day.
    #[test]
    fn peace_bed_row_speed_five_holds_through_a_waiting_order_and_says_why_once_a_day() {
        let start = crate::plan_predicate::date_hour("1939.1.2").unwrap();
        note_plan_wars(&plan_with_a_war_on("1939.9.1"));
        let mut rule = BacklogRule {
            held: Some(5),
            ..Default::default()
        };
        let mut holds = Vec::new();
        let mut h = start;
        while h < start + 58 * 24 {
            // the recorded numbers: the posted order's wait grows 0 -> 12 over a picture's span
            let mut b = bl(
                h,
                5,
                if (h - start) % 24 < 12 { 0 } else { 12 },
                6,
                7.789507355823998,
                false,
            );
            b.cycle_h = Some(3.0);
            b.pending = [0, 0, 0];
            b.decided_per_h = Some(0.25);
            b.verified_per_h = Some(1.0);
            b.hour_ms = Some(31.28889351614531);
            assert!(
                rule.judge(&b, GAME_TOP, true).is_none(),
                "no change at peace at {h}"
            );
            if let Some(r) = &rule.last_hold_row {
                if holds.last() != Some(&r["hour"]) {
                    holds.push(r["hour"].clone());
                }
            }
            h += 12;
        }
        assert_eq!(rule.held, Some(5));
        assert!(
            holds.len() >= 50 && holds.len() <= 59,
            "{} hold rows",
            holds.len()
        );
        assert!(holds
            .windows(2)
            .all(|w| w[1].as_i64().unwrap() - w[0].as_i64().unwrap() >= 24));
        let r = rule.last_hold_row.as_ref().unwrap();
        assert_eq!(r["kind"], json!("speed_hold"));
        assert_eq!(r["situation"], json!("peace"));
        assert_eq!(r["evidence"]["delay_cost"]["hours_matter"], json!(false));
        assert_eq!(r["evidence"]["delay_cost"]["picture_need_h"], json!(24.0));
        assert!(r["inputs"]["oldest_necessary_h"].is_number(), "{r}");
    }

    /// The same numbers inside the planned war's run-up (or with the plan's war dates UNKNOWN):
    /// units orders cost by the hour, the wait counts against its tolerance as before, and the
    /// row names the situation and the war's due hours.
    #[test]
    fn inside_the_planned_wars_run_up_a_waiting_units_order_counts_by_the_hour() {
        let date = crate::plan_predicate::date_hour("1939.9.1").unwrap();
        note_plan_wars(&plan_with_a_war_on("1939.9.1"));
        let mut rule = BacklogRule {
            held: Some(5),
            ..Default::default()
        };
        let start = date - 7 * 24;
        let rows = drive(&mut rule, start..start + 40, GAME_TOP, |h, s| {
            let mut b = bl(h, s, 12, 6, 2.0, false);
            b.cycle_h = Some(3.0);
            b
        });
        assert_eq!(
            rows.first().map(|r| (r["from"].as_u64(), r["to"].as_u64())),
            Some((Some(5), Some(4))),
            "{rows:#?}"
        );
        let ev = &rows[0]["evidence"]["delay_cost"];
        assert_eq!(ev["situation"], json!("war_due"));
        assert_eq!(
            ev["war_due"]["due_h"].as_i64(),
            Some(date - start - 6),
            "{ev}"
        );
        assert_eq!(ev["war_due"]["run_up_from"], json!("op_poland"), "{ev}");
        // the plan's war dates not noted on this thread: UNKNOWN counts against speed 5
        PLAN_WARS.with(|c| *c.borrow_mut() = None);
        let mut rule = BacklogRule {
            held: Some(5),
            ..Default::default()
        };
        let rows = drive(&mut rule, 0..40, GAME_TOP, |h, s| {
            bl(h, s, 12, 6, 1.0, false)
        });
        assert_eq!(
            rows[0]["evidence"]["delay_cost"]["war_due"],
            json!("UNKNOWN"),
            "{rows:#?}"
        );
    }

    /// RECONSIDER UPWARD (the peace bed sat at 4 for 58 days with nothing pending): at peace at 4
    /// with the picture two hours old and nothing dropped, the rule goes back to 5 after one
    /// tolerance of evidence. Orders lost at peace (dropped stale, row after row) are the one
    /// peace trouble: a step down, and back up once the drops stop.
    #[test]
    fn at_peace_a_step_down_is_tested_upward_again_and_only_lost_orders_step_down() {
        let start = crate::plan_predicate::date_hour("1939.1.2").unwrap();
        note_plan_wars(&plan_with_a_war_on("1939.9.1"));
        let at = |stale: usize| {
            move |h: GameHour, s: u8| {
                let mut b = bl(h, s, 12, 6, if s == 5 { 7.8 } else { 2.0 }, false);
                b.cycle_h = Some(3.0);
                b.stale_necessary = stale;
                b
            }
        };
        let mut rule = BacklogRule {
            held: Some(4),
            ..Default::default()
        };
        let rows = drive(&mut rule, start..start + 24, GAME_TOP, at(0));
        assert_eq!(rule.held, Some(5), "{rows:#?}");
        assert_eq!(
            rows[0]["evidence"]["delay_cost"]["situation"],
            json!("peace")
        );
        let rows = drive(&mut rule, start + 24..start + 48, GAME_TOP, at(1));
        assert_eq!(
            rows.first().map(|r| r["to"].as_u64()),
            Some(Some(4)),
            "orders dropped stale: {rows:#?}"
        );
        let rows = drive(&mut rule, start + 48..start + 96, GAME_TOP, at(0));
        assert_eq!(rule.held, Some(5), "the drops stopped: up again {rows:#?}");
        // one stale drop among clear rows moves nothing
        let mut rule = BacklogRule {
            held: Some(5),
            ..Default::default()
        };
        let rows = drive(&mut rule, start..start + 48, GAME_TOP, |h, s| {
            at(usize::from(h == start + 20))(h, s)
        });
        assert!(rows.is_empty(), "{rows:#?}");
    }

    /// THE WAR BED'S DROP TO 2 (fighting, a necessary order waiting, verified 0 of
    /// 1 decided an hour, 238 ms an hour at 3): kept. The same shortfall at peace is a delay of
    /// output only and keeps speed 5.
    #[test]
    fn war_bed_drop_to_two_stays_and_the_same_shortfall_at_peace_keeps_five() {
        note_plan_wars(&plan_with_a_war_on("1939.9.1"));
        let war = |h: GameHour, s: u8| {
            let mut b = bl(h, s, 16, 24, 1.0, true);
            b.cycle_h = Some(3.0);
            b.pending = [0, 1, 2];
            b.verified_per_h = Some(0.0);
            b.decided_per_h = Some(1.0);
            b.hour_ms = Some(238.0);
            b
        };
        let start = crate::plan_predicate::date_hour("1939.9.10").unwrap();
        let mut rule = BacklogRule {
            held: Some(3),
            ..Default::default()
        };
        let rows = drive(&mut rule, start..start + 30, GAME_TOP, war);
        assert_eq!(
            rows.first().map(|r| (r["from"].as_u64(), r["to"].as_u64())),
            Some((Some(3), Some(2))),
            "{rows:#?}"
        );
        assert_eq!(
            rows[0]["evidence"]["delay_cost"]["situation"],
            json!("fighting")
        );
        let peace_start = crate::plan_predicate::date_hour("1939.1.10").unwrap();
        let mut rule = BacklogRule {
            held: Some(5),
            ..Default::default()
        };
        let rows = drive(
            &mut rule,
            peace_start..peace_start + 60,
            GAME_TOP,
            |h, s| {
                let mut b = war(h, s);
                b.at_war = Some(false);
                b.fighting = Some(false);
                b.picture_age_h = Some(7.8);
                b
            },
        );
        assert!(rows.is_empty() && rule.held == Some(5), "{rows:#?}");
    }
}
