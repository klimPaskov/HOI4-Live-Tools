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
//!      is the player's, not the executor's work). MINOR picks run through it (owner, 4 Dec
//!      2026: "yes, speed 5 can run through minor picks"), and only when the heavy work's rhythm
//!      lets it hold for the dwell (RHYTHM): a focus, a research, power spent, a
//!      decision, an adviser are done at 5. It ends at once for heavy work taken, a new
//!      omission, a war or an attack (a dated declaration is war work DECLARE_LEAD ahead, an
//!      operation preparing is heavy work), or a human seen. The plan's other dates are not
//!      read: most are deadlines and notes (film179's plan: 367 dates), and a dated heavy row
//!      ends 5 by its first order.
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
/// The game hour of the last tick that ended at its budget with due rows not reached (plan_run.rs
/// `run`): heavy work for this rule for a game day.
pub(super) const DUE_CUT: &str = "spdw:due_cut";
/// How often the phase is read (game hours): a declaration is seen within a quarter of a day.
const READ_HOURS: GameHour = 6;
/// A loss, an own state lost or a planned war declared counts this long (a game week).
const QUIET: GameHour = 7 * 24;
/// STABILITY (owner, 23 Nov 2026: "make sure that it wouldn't be constant switching of speed, i
/// don't want it to go from 4 then to 3 every few seconds. It still has to be somewhat stable"):
/// a speed, once set, holds at least DWELL_GAME of game time and DWELL_REAL of real time; only a
/// war (declared by us or on us, an operation executing), an attack or heavy work arriving steps
/// down at once (builder 206: the owner's stability, 4 Dec 2026, is a chosen speed held for a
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

/// MANAGEMENT LOAD (owner, 23 Nov 2026: "5 speed is logical for like smaller countries or like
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
/// which it keeps up (its work of a game day done within that day). bu193fa (film binary, 4 Dec
/// 2026): half a day held speed 3 for 81% of the build-up; the measured work (whole acted ticks,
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
    // work (t1939l, 24 Nov 2026: the rule went 3 -> 4 "with only minor work due" eight days after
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
/// begins; never under DECLARE_LEAD nor over DECLARE_LEAD_MAX. J2e (11 Dec 2026): the rule set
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

/// THE STEP'S SPAN BOUNDS THE SPEED (coordinator 9, 11 Dec 2026, after J2e: one 61-second step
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
    // the wait and far phases run minor picks through 4 and 5 by design (owner, 4 Dec 2026);
    // dated work is war and peace work
    if !matches!(phase, "war" | "peace") {
        return (game, None);
    }
    let recent = state.round.longest_step(now, SPAN_DAYS);
    let span = |speed: i64| (recent * 1000.0 / day_ms(state, speed) * 24.0).ceil() as GameHour;
    // AT WAR AND NEAR A DATED COMMITMENT THE FLOOR IS SPEED 1 (coordinator 9, 11 Dec 2026, R-q21:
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
        // in peace never under 3 (the owner, 11 Dec 2026: "2 speed should not be even used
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
/// not hold, `dipready:` unset): no war is coming, so it is no war work (S1936, 11 Dec 2026: the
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
    // DYNAMIC INSIDE A PHASE (the owner, S1936, 11 Dec 2026: "why is it at 2 speed right now?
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

/// FT row 4 (S1936, 13 Dec 2026: the game paused itself at its monthly autosave, 1945.09.01.03,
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
        || !clock_owned(plan)
        || state.skipped(now, "spd", "x")
    {
        return Ok(None);
    }
    // the executor core owns the speed and the resume of an unmade pause (exec_loop's
    // SpeedPolicy::want, one writer): this rule would set it back and the two would fight
    // (and whenever the core runs, hosted by the server or beside the tick: the tick's writer
    // sends nothing to the clock, pauses included)
    if plan["executor"]["core"] == json!(true) || super::units_lane_hosted() {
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
    // S1936 (owner, 11 Dec 2026: "why is the game speed at 3 at peace work?"): starved lanes held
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
        // 5 in a stretch without heavy work whose last fortnight fits in days at 5 (owner, 4 Dec
        // 2026: "speed 5 can run through minor picks"); over 56 days one busy fortnight barred 5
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
    // 24 Nov 2026: the player unpaused at game speed 3 on 30 August, the rule took it for a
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

    /// J2e (11 Dec 2026, run c9q-J2e-leg-v3): at war with FRA and ENG since the save, the rule set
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

    /// J2f (11 Dec 2026, bins/v1201-c9int-zzf): the ticks before 04.03.10 kept the executor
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

    /// J2e (11 Dec 2026): the step of 04.02.13 kept the executor 61 s, 11 game days at speed 3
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
        // owner, 4 Dec 2026: "yes, speed 5 can run through minor picks"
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

    /// S1936 (owner, 11 Dec 2026: "why is the game speed at 3 at peace work?"): starved lanes no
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
        // builder 206: no yearly count of changes; a chosen speed holds its dwell, heavy work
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
        // S1936 (11 Dec 2026): the phase's remembered speed 2 (internal 1, the 01.01 span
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
}
