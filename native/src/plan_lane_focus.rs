//! The focus lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.

use super::*;

/// The plan's focus deadlines: `focus_deadlines` {focus key: "YYYY.MM.DD"} and every checkpoint
/// whose `must` names `focus_completed:<key>` (or `focus_done:<key>`) with its `by`; the earliest
/// date per key, with where it comes from. Pure.
pub(super) fn focus_deadlines(plan: &Value) -> Vec<(String, GameHour, String)> {
    let mut out: HashMap<String, (GameHour, String)> = HashMap::new();
    let mut put = |key: &str, by: GameHour, source: String| {
        let key = key.trim();
        if key.is_empty() {
            return;
        }
        match out.get(key) {
            Some((at, _)) if *at <= by => {}
            _ => {
                out.insert(key.to_string(), (by, source));
            }
        }
    };
    if let Some(map) = plan["focus_deadlines"].as_object() {
        for (key, date) in map {
            if let Some(by) = date.as_str().and_then(crate::plan_predicate::date_hour) {
                put(key, by, "focus_deadlines".into());
            }
        }
    }
    for c in list(plan, "checkpoints") {
        let Some(by) = c["by"].as_str().and_then(crate::plan_predicate::date_hour) else {
            continue;
        };
        let id = item_id(c).unwrap_or_default();
        for must in list(c, "must") {
            let Some(m) = must.as_str() else { continue };
            if let Some(key) = m
                .strip_prefix("focus_completed:")
                .or_else(|| m.strip_prefix("focus_done:"))
            {
                put(key, by, format!("checkpoint {id}"));
            }
        }
    }
    let mut rows: Vec<(String, GameHour, String)> =
        out.into_iter().map(|(k, (by, src))| (k, by, src)).collect();
    rows.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    rows
}

/// T160-7: days of progress the game holds for the next focus: while the slot has stood empty
/// since `empty_since`, that many days up to the files' MAX_SAVED_FOCUS_PROGRESS (the reply's
/// `saved_progress_max_days`); 0 while a focus runs or when the files do not say. Pure.
pub(super) fn banked_days(reply: &Value, empty_since: Option<GameHour>, now: GameHour) -> f64 {
    let (Some(max), Some(since)) = (reply["saved_progress_max_days"].as_f64(), empty_since) else {
        return 0.0;
    };
    ((now - since).max(0) as f64 / DAY as f64).min(max.max(0.0))
}

/// The declaration dates the plan's `diplomacy` declare rows give `target` (the `date >= D` atoms
/// of their `when`, the latest of a row's), earliest first. Pure.
pub(super) fn declaration_dates(plan: &Value, target: &str) -> Vec<GameHour> {
    fn dates(v: &Value, out: &mut Vec<GameHour>) {
        match v {
            Value::String(t) => {
                let t = t.trim();
                let t = t.strip_prefix("date:").unwrap_or(t).trim();
                if let Some(d) = t.strip_prefix("date").map(str::trim) {
                    if let Some(h) = d
                        .strip_prefix(">=")
                        .or_else(|| d.strip_prefix('>'))
                        .and_then(|d| crate::plan_predicate::date_hour(d.trim()))
                    {
                        out.push(h);
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|x| dates(x, out)),
            Value::Object(map) => map.values().for_each(|x| dates(x, out)),
            _ => {}
        }
    }
    let mut out: Vec<GameHour> = list(plan, "diplomacy")
        .iter()
        .filter(|r| {
            text(&r["action"]) == "declare" && text(&r["target"]).eq_ignore_ascii_case(target)
        })
        .filter_map(|r| {
            let mut d = Vec::new();
            dates(&r["when"], &mut d);
            d.into_iter().max()
        })
        .collect();
    out.sort_unstable();
    out
}

/// T160-7: the earliest finish of every war-goal focus (`focus_wargoals` {focus: [{target, type,
/// expire_days, delay_days}]}, written from the files by `facts.py focus-wargoals`): its war goal
/// lapses `delay + expire` days after the focus completes, so it must finish no earlier than the
/// declaration date minus that, one day kept so the goal stands on the day. The latest such date
/// of a focus wins, with why. Pure.
pub(super) fn wargoal_earliest(plan: &Value) -> Vec<(String, GameHour, String)> {
    let mut out: Vec<(String, GameHour, String)> = Vec::new();
    let Some(map) = plan["focus_wargoals"].as_object() else {
        return out;
    };
    for (key, goals) in map {
        let mut best: Option<(GameHour, String)> = None;
        for g in goals.as_array().map(Vec::as_slice).unwrap_or_default() {
            let target = text(&g["target"]).trim().to_uppercase();
            let expire = g["expire_days"].as_f64().unwrap_or(0.0);
            if target.is_empty() || expire <= 0.0 {
                continue;
            }
            let delay = g["delay_days"].as_f64().unwrap_or(0.0).max(0.0);
            let Some(declare) = declaration_dates(plan, &target).into_iter().next() else {
                continue;
            };
            let life = ((expire + delay - 1.0).max(0.0) * DAY as f64).round() as GameHour;
            let at = declare - life;
            if best.as_ref().is_none_or(|(b, _)| at > *b) {
                best = Some((
                    at,
                    format!(
                        "its {} war goal on {target} lapses {expire} days after it ({delay} days of \
                         events first) and the declaration is {} (focus_wargoals)",
                        text(&g["type"]),
                        hour_ymd(declare)
                    ),
                ));
            }
        }
        if let Some((at, why)) = best {
            out.push((key.clone(), at, why));
        }
    }
    out.sort();
    out
}

/// The war-goal focuses that may not start yet: a start now would finish (its days less the banked
/// progress) before its earliest finish (`wargoal_earliest`). One read of the files' days.
pub(super) fn wargoal_windows(
    state: &State,
    tools: &dyn Tools,
    plan: &Value,
    completed: &[String],
    now: GameHour,
) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let guards: Vec<(String, GameHour, String)> = wargoal_earliest(plan)
        .into_iter()
        .filter(|(k, _, _)| !completed.contains(k))
        .collect();
    if guards.is_empty() {
        return out;
    }
    let keys: Vec<&String> = guards.iter().map(|(k, _, _)| k).collect();
    let reply = tools
        .call("hoi4_focus_available", &json!({"focuses": keys}))
        .unwrap_or(Value::Null);
    let banked = banked_days(&reply, state.stages.owned_empty_since[1], now);
    for (key, earliest, why) in guards {
        let days = list(&reply, "focuses")
            .iter()
            .find(|r| r["focus"].as_str() == Some(key.as_str()))
            .and_then(|r| r["days"].as_f64())
            .unwrap_or(0.0);
        let takes = ((days - banked).max(0.0) * DAY as f64).round() as GameHour;
        if now + takes < earliest {
            out.insert(
                key,
                format!(
                    "not before {} (finishes no earlier than {}: {why})",
                    hour_ymd(earliest - takes),
                    hour_ymd(earliest)
                ),
            );
        }
    }
    out
}

/// The slack of every open focus deadline from the files' chain of each (hoi4_focus_available
/// `chain`, `chain_days`): the date minus now minus the chain's days. A deadline the files cannot
/// time is left out. Pure apart from the one read.
pub(super) fn focus_slacks(
    tools: &dyn Tools,
    deadlines: &[(String, GameHour, String)],
    completed: &[String],
    empty_since: Option<GameHour>,
    now: GameHour,
) -> Vec<FocusSlack> {
    let open: Vec<&(String, GameHour, String)> = deadlines
        .iter()
        .filter(|(k, _, _)| !completed.contains(k))
        .take(32)
        .collect();
    if open.is_empty() {
        return Vec::new();
    }
    let keys: Vec<&String> = open.iter().map(|(k, _, _)| k).collect();
    let Ok(reply) = tools.call("hoi4_focus_available", &json!({"focuses": keys})) else {
        return Vec::new();
    };
    // T160-7: the progress the game banked while the slot stood empty comes off the next chain
    let banked = banked_days(&reply, empty_since, now);
    let mut out = Vec::new();
    for (key, by, source) in open {
        let Some(row) = list(&reply, "focuses")
            .iter()
            .find(|r| r["focus"].as_str() == Some(key.as_str()))
            .cloned()
        else {
            continue;
        };
        let Some(days) = row["chain_days"].as_f64() else {
            continue;
        };
        out.push(FocusSlack {
            key: key.clone(),
            by: *by,
            source: source.clone(),
            chain: strings(&row, "chain"),
            serving: strings(&row, "serving"),
            slack: by - now - ((days - banked).max(0.0) * DAY as f64).round() as GameHour,
            left: by - now,
        });
    }
    out
}

/// The path with the deadline chains first: the path keys that serve an open deadline ordered by
/// the least slack of the deadlines they serve, the chain's own keys first, then path order; then
/// the other path keys in their order. Pure.
pub(super) fn deadline_first(path: &[String], slacks: &[FocusSlack]) -> Vec<String> {
    // path key -> (least slack of the deadlines it serves, its place in that chain: a key the
    // shortest chain does not take comes after the chain's own keys)
    let mut least: HashMap<&str, (GameHour, usize)> = HashMap::new();
    for s in slacks {
        for key in path {
            let at = match s.chain.iter().position(|c| c == key) {
                Some(at) => at,
                None if s.serving.contains(key) => s.chain.len(),
                None => continue,
            };
            let best = least.entry(key.as_str()).or_insert((s.slack, at));
            *best = (*best).min((s.slack, at));
        }
    }
    // only keys the plan lists move: a prerequisite group's other members may exclude the
    // plan's own branch, so the lane never starts an unlisted one for a deadline
    let mut chained: Vec<String> = path
        .iter()
        .filter(|k| least.contains_key(k.as_str()))
        .cloned()
        .collect();
    // a stable sort: path order breaks ties
    chained.sort_by_key(|k| least[k.as_str()]);
    chained.extend(
        path.iter()
            .filter(|k| !least.contains_key(k.as_str()))
            .cloned(),
    );
    chained
}

/// Whether a key may fill the slot while deadline chains are open: a chain key always; another
/// key only when the plan marks it harmless (`focus_harmless`; with no such list every key may)
/// and, when its days are known, only when they fit in the least slack of the open chains (a
/// filler longer than that makes a deadline fail). Returns why not. Pure.
pub(super) fn filler_refusal(
    key: &str,
    plan: &Value,
    slacks: &[FocusSlack],
    days: Option<f64>,
) -> Option<String> {
    if slacks.is_empty()
        || slacks
            .iter()
            .any(|s| s.chain.iter().chain(&s.serving).any(|c| c == key))
    {
        return None;
    }
    if let Some(harmless) = plan["focus_harmless"].as_array() {
        if !harmless.iter().any(|h| h.as_str() == Some(key)) {
            return Some("not a deadline chain's and not marked harmless (focus_harmless)".into());
        }
    }
    // T160-2: the plan's slip allowance (`focus_slip`, days) comes off every slack, so a filler
    // never eats the margin a refusal or a longer branch needs (b7 wrote it as 576 hold clauses)
    let slip = plan["focus_slip"]
        .as_f64()
        .filter(|d| d.is_finite() && *d > 0.0)
        .map_or(0, |d| (d * DAY as f64).round() as GameHour);
    // T160-1: a chain already late (slack below zero) keeps holding fillers at slack zero until its
    // date passes: it left the test before, and with every chain late any filler could start
    // (walk 160: Molotov-Ribbentrop refused 30 days, a 70-day filler took the slot)
    let (tight, room) = slacks
        .iter()
        .filter(|s| s.left > 0)
        .map(|s| (s, (s.slack - slip).max(0)))
        .min_by_key(|(_, room)| *room)?;
    let days = days?;
    let hours = (days * DAY as f64).round() as GameHour;
    (hours > room).then(|| {
        if tight.slack < 0 {
            format!(
                "a filler of {days:.0} days waits: {} is already {} days late (its chain cannot meet {}); \
                 its chain alone has the slot until that date",
                tight.key,
                (-tight.slack + DAY - 1) / DAY,
                tight.source
            )
        } else {
            format!(
                "a filler of {days:.0} days would make {} late (its chain leaves {} days to {}{})",
                tight.key,
                tight.slack / DAY,
                tight.source,
                if slip > 0 {
                    format!(", less the plan's slip of {} days", slip / DAY)
                } else {
                    String::new()
                }
            )
        }
    })
}

/// Judge the deadlines once a game day; a deadline whose chain can no longer finish in time is
/// named once, the day it happens, as a missed checkpoint (the feed wakes the player and the
/// strategist; the checkpoint itself is still judged on its date).
/// Memory keys of the focus slack read: the completed count it was read with, and its hour.
const FOCUS_SLACK_DONE: &str = "focusslack:completed";
const FOCUS_SLACK_AT: &str = "focusslack:at";

pub(super) fn judge_focus_deadlines(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    completed: &[String],
    now: GameHour,
) -> Vec<FocusSlack> {
    if let Some((at, rows)) = &state.stages.focus_slacks {
        if now - *at < DAY {
            return rows.clone();
        }
    }
    // the files' chains change only when a focus completes: within a week of the last read and
    // with the same completed focuses, the slacks are the last ones less the time gone (each
    // read asks the game whether every key can start, 1-2 s a call on a clean 1939 start,
    // twice a tick)
    let done_n = completed.len() as GameHour;
    let reread = state.done.get(FOCUS_SLACK_DONE).copied() != Some(done_n);
    let since = state.done.get(FOCUS_SLACK_AT).copied();
    let rows = match (&state.stages.focus_slacks, since) {
        (Some((at, rows)), Some(read_at)) if !reread && now - read_at < 7 * DAY => {
            let gone = now - *at;
            rows.iter()
                .cloned()
                .map(|mut r| {
                    r.slack -= gone;
                    r.left -= gone;
                    r
                })
                .collect()
        }
        _ => {
            let deadlines = focus_deadlines(plan);
            state.done.insert(FOCUS_SLACK_DONE.into(), done_n);
            state.done.insert(FOCUS_SLACK_AT.into(), now);
            focus_slacks(
                tools,
                &deadlines,
                completed,
                state.stages.owned_empty_since[1],
                now,
            )
        }
    };
    for s in rows.iter().filter(|s| s.slack < 0) {
        if !state.stages.focus_late.insert(s.key.clone()) {
            continue;
        }
        let detail = json!({"focus": s.key, "by": s.by, "source": s.source, "chain": s.chain,
            "late_days": (-s.slack + DAY - 1) / DAY, "early": true, "game_hour": now});
        crate::watch::feed().note(crate::watch::CHECKPOINT_MISSED, true, detail.clone());
        state
            .strategy
            .news
            .push(json!({"kind": crate::watch::CHECKPOINT_MISSED, "detail": detail}));
    }
    state.stages.focus_slacks = Some((now, rows.clone()));
    rows
}

/// The national focus (a lane): the next focus of the path, else the fallback. Its stage line
/// is also the lane's note, so the no_national_focus row quotes it (t1939n: the
/// line lived in the digest alone and the row read "no reason given" for 81 days).
pub(super) fn focus_lane(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let out = focus_lane_inner(state, tools, plan, lease, now);
    if let Some((line, _)) = state.stages.focus.clone() {
        plan_manage::note(state, "focus", line);
    }
    out
}

/// The plan's `focus_when` {focus key: predicate}: the not yet completed keys whose window is not
/// open now, with why (the predicate's false or unknown atoms).
pub(super) fn focus_windows(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    completed: &[String],
    now: GameHour,
) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(windows) = plan["focus_when"].as_object() else {
        return out;
    };
    for (key, when) in windows {
        if completed.contains(key) {
            continue;
        }
        match judge(state, tools, when, now) {
            Truth::True => {}
            Truth::False => {
                out.insert(key.clone(), format!("until {}", when_text(when)));
            }
            Truth::Unknown => {
                out.insert(key.clone(), format!("unreadable: {}", when_text(when)));
            }
        }
    }
    out
}

pub(super) fn when_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The refused keys a newly completed focus gives a fresh try (removed from `refused`): every
/// key but those the game refused while the files could not judge them, which keep their count
/// and wait; pure.
pub(super) fn refused_cleared_by_completion(
    refused: &mut HashMap<String, u32>,
    unjudged: &HashSet<String>,
) -> Vec<String> {
    let mut cleared: Vec<String> = refused
        .keys()
        .filter(|k| !unjudged.contains(*k))
        .cloned()
        .collect();
    cleared.sort_unstable();
    for key in &cleared {
        refused.remove(key);
    }
    cleared
}

/// The focus order of one tick: a missed checkpoint's focuses first, then the path, keys the
/// GUI failed to start FOCUS_GUI_FAILS times in a row behind the rest; pure.
pub(super) fn focus_order(
    urgent: &[String],
    keys: &[String],
    completed: &[String],
    gui_fails: &HashMap<String, u32>,
) -> Vec<String> {
    let mut out: Vec<String> = urgent
        .iter()
        .chain(keys)
        .filter(|k| !completed.contains(*k))
        .fold(Vec::new(), |mut v, k| {
            if !v.contains(k) {
                v.push(k.clone());
            }
            v
        });
    out.sort_by_key(|k| gui_fails.get(k).is_some_and(|n| *n >= FOCUS_GUI_FAILS));
    out
}

pub(super) fn focus_lane_inner(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let focus = tools.call("hoi4_focus_completed", &json!({"limit": 100}))?;
    // the deadlines are judged every day, a focus running or not: a chain that can no longer
    // finish in time is named the day it happens
    let slacks = judge_focus_deadlines(state, tools, plan, &strings(&focus, "completed"), now);
    // what the completed focuses were expected to change, read back (outcome rows)
    plan_outcome::outcome_step(state, tools, plan, &strings(&focus, "completed"), now);
    // what changed around us that we did not order, once a game day (world_change rows)
    plan_outcome::world_step(state, tools, plan, now);
    if let Some(active) = focus["active_key"].as_str() {
        state.stages.focus = Some((format!("focus: active {active}"), false));
    } else {
        let completed = strings(&focus, "completed");
        state.stages.focus_urgent.retain(|k| !completed.contains(k));
        // the chain with the least slack to its deadline goes first (the plan's path order
        // breaks ties and orders the rest)
        let path = focus_order(
            &state.stages.focus_urgent,
            &deadline_first(&strings(plan, "focus_path"), &slacks),
            &completed,
            &state.stages.focus_gui_fails,
        );
        let fallback = focus_order(
            &[],
            &strings(plan, "focus_fallback"),
            &completed,
            &state.stages.focus_gui_fails,
        );
        // The next focus of the path, waiting out a passing failure (a GUI read, not a refusal
        // by the game), holds the step: no later focus starts in its place. g17b:
        // Reorganize the Wehrmacht failed once on gui_target_unavailable, a fallback focus of 35
        // days started the next tick, and two checkpoints were missed. After three such failures
        // in a row it no longer holds.
        let held: Option<String> = path
            .iter()
            .find(|f| !completed.contains(*f))
            .filter(|f| {
                state.skipped(now, "focus", f)
                    && state
                        .stages
                        .focus_why
                        .get(*f)
                        .is_some_and(|c| focus_failure_passing(c))
                    && state
                        .failed_run
                        .get(&format!("hoi4_focus_start {}", json!({"focus": f})))
                        .is_none_or(|(n, _)| *n < 3)
                    && state
                        .stages
                        .focus_gui_fails
                        .get(*f)
                        .is_none_or(|n| *n < FOCUS_GUI_FAILS)
            })
            .cloned();
        // `focus_when`: a focus kept for its window (a one-shot benefit taken when it pays, e.g.
        // a focus held after its prerequisite until a date or a state): not started while its
        // predicate does not hold; the keys after it go on meanwhile
        let mut window = focus_windows(state, tools, plan, &completed, now);
        // T160-7: a war-goal focus finishes no earlier than its goal can stand to the declaration
        for (key, why) in wargoal_windows(state, tools, plan, &completed, now) {
            window.entry(key).or_insert(why);
        }
        let startable = |state: &State, keys: &[String]| -> Vec<String> {
            if held.is_some() {
                return Vec::new();
            }
            keys.iter()
                .filter(|f| {
                    !completed.contains(*f)
                        && !state.skipped(now, "focus", f)
                        && !window.contains_key(*f)
                        && filler_refusal(f, plan, &slacks, None).is_none()
                })
                .cloned()
                .collect()
        };
        // A completed focus can unlock others: every refused key gets a fresh try at once.
        if state.stages.focus_refused_at_completed != completed.len() {
            state.stages.focus_refused_at_completed = completed.len();
            let refused = refused_cleared_by_completion(
                &mut state.stages.focus_refused,
                &state.stages.focus_refused_unjudged,
            );
            for key in refused {
                state.bad.remove(&skip_key("focus", &key));
                // the game changed under the order: it is no longer the same order
                state.ledger_forget("hoi4_focus_start", &json!({"focus": key}));
            }
        }
        // As many keys as one files question takes (FOCUS_ASK_PATH + FOCUS_ASK_FALLBACK = 32): a
        // key the files call unavailable costs no input, so a short list let the keys the files
        // refuse every day fill it and hide an unjudged key behind them, and the rescue then
        // started file-available keys after it (bu4g: eight refused path keys hid
        // GER_danzig_or_war, unknown on has_civil_war, while Molotov-Ribbentrop and Anti-Comintern
        // started ahead of it)
        let mut candidates: Vec<String> = startable(state, &path)
            .into_iter()
            .take(FOCUS_ASK_PATH)
            .collect();
        candidates.extend(
            startable(state, &fallback)
                .into_iter()
                .take(FOCUS_ASK_FALLBACK),
        );
        // What the game's own files and the readable state settle is asked first, without input:
        // a focus known to be unavailable is never opened (one shakedown opened three such
        // focuses about a hundred times at 7 to 12 s each).
        // With every listed key waiting out a refusal there is nothing to ask about, yet a war
        // that ends must still be noticed: the refused keys are asked about once a game day.
        let mut watch: Vec<String> = Vec::new();
        if candidates.is_empty()
            && !state.stages.focus_refused.is_empty()
            && now - state.stages.focus_wars_read >= DAY
        {
            watch = state.stages.focus_refused.keys().cloned().collect();
            watch.sort_unstable();
            state.stages.focus_wars_read = now;
        }
        let mut known = focus_verdicts(
            tools,
            if watch.is_empty() {
                &candidates
            } else {
                &watch
            },
        );
        if let Some(wars) = known.wars.clone() {
            state.stages.focus_wars_read = now;
            let before = state.stages.focus_refused_wars.replace(wars.clone());
            if before.is_some_and(|b| b != wars) && !state.stages.focus_refused.is_empty() {
                // A war started or ended: every refused key gets a fresh try at once.
                let refused: Vec<String> =
                    state.stages.focus_refused.drain().map(|(k, _)| k).collect();
                state.stages.focus_refused_unjudged.clear();
                for key in refused {
                    state.bad.remove(&skip_key("focus", &key));
                    state.ledger_forget("hoi4_focus_start", &json!({"focus": key}));
                }
                candidates = startable(state, &path)
                    .into_iter()
                    .take(FOCUS_ASK_PATH)
                    .collect();
                candidates.extend(
                    startable(state, &fallback)
                        .into_iter()
                        .take(FOCUS_ASK_FALLBACK),
                );
                known = focus_verdicts(tools, &candidates);
            }
        }
        // For the rest, whether a focus can start is only known from its detail window, and one
        // look costs seconds of the input lane (a far node up to the whole action deadline). One
        // tick looks at no more than this many refused focuses; the rest keep their turn for the
        // next tick.
        let mut probes_left = FOCUS_PROBES_PER_TICK;
        // A key the files cannot judge (its `available` reads what no file holds) is tried at
        // most once a tick, and only before the game has refused a key in this tick: after such
        // a refusal only keys the files call available follow (g115a: GER_anschluss
        // refused by the game, then GER_demand_sudetenland and GER_the_four_year_plan in the
        // same second, all unjudged).
        let mut unjudged_tried = false;
        for key in candidates {
            if let Some(why) = filler_refusal(&key, plan, &slacks, known.days.get(&key).copied()) {
                // a filler that would make a deadline late waits for the chain (read again
                // after a game day, no input spent)
                state.skip(now, "focus", &key, DAY);
                state
                    .stages
                    .focus_why
                    .insert(key, format!("filler held: {why}"));
                continue;
            }
            if let Some(what) = known.unknown.get(&key) {
                if unjudged_tried {
                    state.stages.focus_why.insert(
                        key.clone(),
                        format!("not judged ({what}); waits for the next tick"),
                    );
                    continue;
                }
                unjudged_tried = true;
            }
            if let Some(why) = known.unavailable.get(&key) {
                // Read again after a game day: no input was spent, so no back-off is needed.
                state.skip(
                    now,
                    "focus",
                    &key,
                    skip_hours(plan, "focus_unavailable", DAY),
                );
                state
                    .stages
                    .focus_why
                    .insert(key, format!("unavailable ({why})"));
                continue;
            }
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_focus_start",
                json!({"focus": key}),
                "fo",
            )?;
            let code = why.split(':').next().unwrap_or("").trim();
            if ok || matches!(code, "nothing_to_change" | "focus_completed") {
                // started, or already running or done (the tool read it so before any input):
                // not a refusal of the key
                state.stages.focus_why.remove(&key);
                state.stages.focus_gui_fails.remove(&key);
                state.stages.focus_refused_unjudged.remove(&key);
                state.stages.focus_refused.remove(&key);
                state.stages.focus = Some((format!("focus: started {key}"), false));
                return Ok(Some(if ok {
                    format!("focus {key}")
                } else {
                    format!("focus {key}: already ({why})")
                }));
            }
            if code == "focus_slot_busy" {
                // another focus runs (this tick's read was older than the tool's): the key is not
                // refused, the focus step waits for the slot
                state.stages.focus = Some((format!("focus: slot busy ({why})"), false));
                return Ok(Some(format!("focus {key}: false {why}")));
            }
            // A focus the game disables (requirements, exclusive branch) waits 10 game days
            // (6 game hours was under a second at speed 3) and does not hold up the next key.
            // Anything else (a torn read, a readback) ends the focus step for this tick: going on
            // to the next key started focuses out of plan order (w24).
            let blocked = why.contains("focus_not_available")
                || why.contains("refused_by_game_check")
                || why.contains("prerequisite")
                || why.contains("exclusive")
                || why.contains("invalid_target");
            if blocked {
                // the game refused a key: an unjudged one does not follow in this tick
                unjudged_tried = true;
            }
            let mut gui_failed = 0;
            let hours = if blocked {
                // The same focus refused again and again waits twice as long each time (10, 20,
                // 40, 80 game days by default): in one shakedown three fallback focuses that
                // could not start yet were opened about a hundred times, a quarter of the
                // input lane.
                if known.unknown.contains_key(&key) {
                    state.stages.focus_refused_unjudged.insert(key.clone());
                }
                let refusals = state.stages.focus_refused.entry(key.clone()).or_insert(0);
                let doubling = 1 << (*refusals).min(FOCUS_REFUSAL_DOUBLINGS);
                *refusals += 1;
                skip_hours(plan, "focus_blocked", 10 * DAY) * doubling
            } else {
                // A start the GUI failed (the game did not refuse it): the key waits a day, then
                // twice as long each time it fails again, and from FOCUS_GUI_FAILS on it stands
                // behind every other startable key (see `focus_order`)
                let fails = state.stages.focus_gui_fails.entry(key.clone()).or_insert(0);
                *fails += 1;
                gui_failed = *fails;
                skip_hours(plan, "focus", DAY) << (*fails - 1).min(FOCUS_REFUSAL_DOUBLINGS)
            };
            state.skip(now, "focus", &key, hours);
            let code = why.split(':').next().unwrap_or("refused").to_string();
            let shown = match known.unknown.get(&key) {
                Some(what) => format!("{code} (the files could not judge: {what})"),
                None => code.clone(),
            };
            state.stages.focus_why.insert(key.clone(), shown);
            if gui_failed >= FOCUS_GUI_FAILS {
                // this key cannot be started by the GUI for now: the next one gets its chance in
                // the same tick, and the lane says why the plan's order changed
                state.stages.focus = Some((
                    format!(
                        "focus: {key} failed {gui_failed} times in a row on the GUI path ({code}): it \
                         waits {} game days behind the other startable focuses",
                        hours / DAY
                    ),
                    false,
                ));
                probes_left = probes_left.saturating_sub(1);
                if probes_left == 0 {
                    break;
                }
                continue;
            }
            if !blocked {
                break;
            }
            probes_left -= 1;
            if probes_left == 0 {
                break;
            }
        }
        // Rescue: nothing started and no focus runs. The game's own rules are asked about every
        // open key of the path and the fallback (skip timers aside), and the first one certain to
        // be available starts: a refused key at the head of the path left the focus idle about 55
        // game days while later keys could start (g17j2 1937.1-2).
        if held.is_none() && !state.skipped(now, "focusrescue", "x") {
            state.skip(now, "focusrescue", "x", DAY);
            // a key kept for its `focus_when` window is never rescued: bu153b started
            // GER_anti_comintern_pact (gated to 1939.2.1) and GER_war_with_the_ussr (gated to
            // 1941.2.21) in 1937 by this rescue, and the Soviet war goal ruled out the pact
            let open: Vec<String> = path
                .iter()
                .chain(&fallback)
                .filter(|f| {
                    !completed.contains(*f)
                        && !window.contains_key(*f)
                        && filler_refusal(f, plan, &slacks, None).is_none()
                })
                .take(32)
                .cloned()
                .collect();
            if !open.is_empty() {
                if let Ok(reply) = tools.call("hoi4_focus_available", &json!({"focuses": open})) {
                    // an unjudged key the game has not refused stands in its place in the
                    // order: a file-available key behind it does not jump it (bu4g); it is
                    // tried, and the game decides
                    let unjudged: Vec<String> = list(&reply, "focuses")
                        .iter()
                        .filter(|r| r["state"] == json!("unknown"))
                        .filter_map(|r| r["focus"].as_str().map(str::to_string))
                        .filter(|k| {
                            !state.skipped(now, "focus", k)
                                && !state.stages.focus_refused.contains_key(k)
                        })
                        .collect();
                    // a filler too long for the least slack is no rescue either
                    let ready: Vec<String> = list(&reply, "focuses")
                        .iter()
                        .filter(|r| {
                            r["state"] == json!("available")
                                || r["focus"]
                                    .as_str()
                                    .is_some_and(|k| unjudged.iter().any(|u| u == k))
                        })
                        .filter_map(|r| {
                            let key = r["focus"].as_str()?;
                            filler_refusal(key, plan, &slacks, r["days"].as_f64())
                                .is_none()
                                .then(|| key.to_string())
                        })
                        .collect();
                    // THE SLOT IS NEVER LEFT EMPTY (S1936: the national focus stood
                    // empty from 1938.08.18 into 1939.03 while every filler was held as too long
                    // for the least slack): with no filler that fits, the shortest available one
                    // takes the slot (an empty slot makes no chain earlier)
                    let shortest: Option<String> = if ready.is_empty() {
                        list(&reply, "focuses")
                            .iter()
                            .filter(|r| r["state"] == json!("available"))
                            .filter_map(|r| {
                                let key = r["focus"].as_str()?;
                                // a key skipped only as a filler too long is what this takes
                                let held_filler = state
                                    .stages
                                    .focus_why
                                    .get(key)
                                    .is_some_and(|w| w.starts_with("filler held"));
                                (filler_refusal(key, plan, &slacks, None).is_none()
                                    && (held_filler || !state.skipped(now, "focus", key)))
                                .then(|| (key.to_string(), r["days"].as_f64().unwrap_or(f64::MAX)))
                            })
                            .min_by(|a, b| a.1.total_cmp(&b.1))
                            .map(|(k, _)| k)
                    } else {
                        None
                    };
                    // `open` is in focus_order: a key the GUI failed comes after every other
                    // ready one, so the rescue never sends it again while another can start
                    if let Some(key) = open
                        .iter()
                        .find(|k| ready.contains(k) && !state.skipped(now, "focus", k))
                        .or_else(|| {
                            // a key the game refused since the last completion is not sent
                            // again unchanged: the focus owner fills the slot instead
                            open.iter().find(|k| {
                                ready.contains(k)
                                    && !state.stages.focus_refused.contains_key(*k)
                                    && state
                                        .stages
                                        .focus_gui_fails
                                        .get(*k)
                                        .is_none_or(|n| *n < FOCUS_GUI_FAILS)
                            })
                        })
                        .cloned()
                        .or(shortest)
                        // after this tick's refusal an unjudged key waits for the next tick,
                        // and nothing behind it starts meanwhile
                        .filter(|k| !(unjudged_tried && unjudged.contains(k)))
                    {
                        state.ledger_forget("hoi4_focus_start", &json!({"focus": key}));
                        let (ok, why) = state.act(
                            tools,
                            lease,
                            "hoi4_focus_start",
                            json!({"focus": key}),
                            "fo",
                        )?;
                        if ok {
                            state.stages.focus_why.remove(&key);
                            state.stages.focus_gui_fails.remove(&key);
                            state.stages.focus =
                                Some((format!("focus: started {key} (rescue)"), false));
                            return Ok(Some(format!("focus {key} (rescue: the next keys waited)")));
                        }
                        state.stages.focus_why.insert(key, why);
                    }
                }
            }
        }
        if !strings(plan, "focus_path").is_empty() || !strings(plan, "focus_fallback").is_empty() {
            let left = startable(state, &path).len() + startable(state, &fallback).len();
            let all_done = path.iter().chain(&fallback).all(|f| completed.contains(f));
            let blocked = focus_blocked(state, plan, now);
            let line = if all_done {
                "focus: none active, focus_path and focus_fallback are all completed".to_string()
            } else {
                let mut behind: Vec<String> = state
                    .stages
                    .focus_gui_fails
                    .iter()
                    .filter(|(_, n)| **n >= FOCUS_GUI_FAILS)
                    .map(|(k, n)| format!("{k} ({n} GUI failures)"))
                    .collect();
                behind.sort();
                format!(
                    "focus: none active, nothing started; blocked [{}]{}",
                    blocked.join(", "),
                    if behind.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "; behind the others after failed starts: {}",
                            behind.join(", ")
                        )
                    }
                )
            };
            let line = if window.is_empty() {
                line
            } else {
                let mut w: Vec<String> = window
                    .iter()
                    .map(|(k, why)| format!("{k} ({why})"))
                    .collect();
                w.sort();
                format!("{line}; kept for their window: {}", w.join(", "))
            };
            state.stages.focus = Some((line, left == 0));
        }
        if let Some(key) = &held {
            let code = state.stages.focus_why.get(key).cloned().unwrap_or_default();
            state.stages.focus = Some((
                format!(
                    "focus: none active, waits for {key} (its last try failed: {code}; no later \
                     focus starts first)"
                ),
                false,
            ));
        } else {
            // the plan's keys started nothing: the focus owner takes the best focus the tree
            // lets start, so the slot is never left empty (the plan is a prior, not a list)
            let mut path_keys = strings(plan, "focus_path");
            path_keys.extend(strings(plan, "focus_fallback"));
            let resting: Vec<String> = path_keys
                .iter()
                .filter(|k| state.skipped(now, "focus", k))
                .cloned()
                .collect();
            let filler = |key: &str, days: Option<f64>| -> Option<String> {
                if let Some(why) = window.get(key) {
                    return Some(format!("{key} is kept for its window ({why})"));
                }
                if resting.iter().any(|k| k == key) {
                    return Some(format!("{key} rests after its last refusal"));
                }
                filler_refusal(key, plan, &slacks, days)
            };
            if let Some(out) = focus_owner_fill(
                state, tools, plan, lease, now, &completed, &path_keys, &filler,
            )? {
                return Ok(Some(out));
            }
        }
    }
    Ok(None)
}

/// Every focus of the loaded tree not yet completed, with the files' (or the game's) verdict:
/// `hoi4_focus_list` pages, then `hoi4_focus_available` in the chunks it takes. None when the
/// tree cannot be read.
pub(super) fn focus_tree_rows(tools: &dyn Tools, completed: &[String]) -> Option<Value> {
    let mut keys: Vec<String> = Vec::new();
    let mut offset = 0;
    loop {
        let page = tools
            .call("hoi4_focus_list", &json!({"offset": offset, "limit": 100}))
            .ok()?;
        for row in list(&page, "focuses") {
            let key = text(&row["key"]);
            if !key.is_empty() && !completed.iter().any(|c| c == key) {
                keys.push(key.to_string());
            }
        }
        match page["next_offset"].as_i64() {
            Some(next) if next > offset && next <= 4096 => offset = next,
            _ => break,
        }
    }
    let mut rows: Vec<Value> = Vec::new();
    for chunk in keys.chunks(32) {
        if let Ok(reply) = tools.call("hoi4_focus_available", &json!({"focuses": chunk})) {
            rows.extend(list(&reply, "focuses").iter().cloned());
        }
    }
    Some(json!({"focuses": rows}))
}

/// The focus owner (`crate::owners::Focus`): with the slot empty and none of the plan's keys
/// started, start the best focus the game lets start now (plan keys first, then the plan's
/// harmless keys, then the shortest certain one). A refused focus is held until a focus
/// completes; the next is taken at once. Nothing to start: the owner looks again the next day.
#[allow(clippy::too_many_arguments)]
pub(super) fn focus_owner_fill(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    completed: &[String],
    path_keys: &[String],
    filler: &dyn Fn(&str, Option<f64>) -> Option<String>,
) -> Result<Option<String>> {
    if state.skipped(now, "ownfocus", "x") {
        return Ok(None);
    }
    let Some(rows) = focus_tree_rows(tools, completed) else {
        state.skip(now, "ownfocus", "x", DAY);
        return Ok(None);
    };
    let done: std::collections::BTreeSet<String> = completed.iter().cloned().collect();
    let held = state.owner_held.clone();
    let owner = crate::owners::Focus {
        held: &held,
        completed: &done,
        rows: path_keys.iter().cloned().collect(),
        filler,
    };
    // what leads to each focus the plan's targets name: the value of a focus is what it unlocks
    // toward them
    let wanted = crate::owners::target_focuses(plan, &done);
    let target_rows = if wanted.is_empty() {
        json!({"focuses": []})
    } else {
        tools
            .call("hoi4_focus_available", &json!({"focuses": wanted}))
            .unwrap_or_else(|_| json!({"focuses": []}))
    };
    let pic = crate::owners::picture_with(
        now,
        &[
            (crate::owners::focus_rows_key(), rows),
            (crate::owners::focus_target_rows_key(), target_rows),
        ],
    );
    let Some(sv) = owner.verdict(&pic, plan) else {
        state.skip(now, "ownfocus", "x", DAY);
        return Ok(None);
    };
    let record = crate::owners::record("focus", now, &sv, "hoi4_focus_start", json!({}));
    crate::owners::append_records(state.issues.run_dir(), &[record]);
    let crate::owners::Verdict::Take {
        choice, why: chose, ..
    } = &sv.verdict
    else {
        if let crate::owners::Verdict::Hold { why } = &sv.verdict {
            state.stages.focus = Some((format!("focus: none active, owner holds: {why}"), false));
        }
        state.skip(now, "ownfocus", "x", DAY);
        return Ok(None);
    };
    let key = choice.id.clone();
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_focus_start",
        json!({"focus": key}),
        "fo",
    )?;
    if ok {
        state.stages.focus = Some((format!("focus: started {key} (owner: {chose})"), false));
    } else {
        // held until a focus completes: the same refused start is never sent again
        state.owner_held.insert(
            crate::owners::held_key("focus", &key),
            crate::owners::Focus::dependency(&done),
        );
        state.stages.focus_why.insert(key.clone(), why.clone());
    }
    Ok(Some(format!("focus {key} (owner: {chose}): {ok} {why}")))
}

/// What `hoi4_focus_available` settles about focus keys without input.
#[derive(Default)]
pub(super) struct FocusVerdicts {
    /// key -> the first reason, for the keys that are certainly unavailable now
    pub(crate) unavailable: HashMap<String, String>,
    /// key -> the first thing the files could not judge, for the keys answered "unknown"
    pub(crate) unknown: HashMap<String, String>,
    /// the countries at war with the player, sorted and joined (None: not read)
    pub(crate) wars: Option<String>,
    /// key -> the days the focus takes at plain cost (when the files time it)
    pub(crate) days: HashMap<String, f64>,
}

/// Ask `hoi4_focus_available` about `keys`. A server without the tool, a game whose files
/// cannot be read or a failed read settles nothing: every key is then tried in the game as before.
pub(super) fn focus_verdicts(tools: &dyn Tools, keys: &[String]) -> FocusVerdicts {
    let mut out = FocusVerdicts::default();
    // The tool takes 32 keys and plan keys it would refuse (odd characters) are left to the game.
    let ask: Vec<&String> = keys
        .iter()
        .filter(|k| {
            !k.is_empty()
                && k.len() <= 128
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
        .take(32)
        .collect();
    if ask.is_empty() {
        return out;
    }
    let Ok(reply) = tools.call("hoi4_focus_available", &json!({"focuses": ask})) else {
        return out;
    };
    out.wars = reply["wars"].as_array().map(|list| {
        let mut tags: Vec<&str> = list.iter().filter_map(Value::as_str).collect();
        tags.sort_unstable();
        tags.join(",")
    });
    for row in reply["focuses"].as_array().into_iter().flatten() {
        let Some(key) = row["focus"].as_str() else {
            continue;
        };
        if let Some(days) = row["days"].as_f64() {
            out.days.insert(key.to_string(), days);
        }
        if row["state"] == json!("unknown") {
            let what: String = row["unknown"][0]
                .as_str()
                .unwrap_or("not judged")
                .chars()
                .take(100)
                .collect();
            out.unknown.insert(key.to_string(), what);
            continue;
        }
        if row["state"] != json!("unavailable") {
            continue;
        }
        let why: String = row["why"][0]
            .as_str()
            .unwrap_or("requirements unmet")
            .chars()
            .take(100)
            .collect();
        out.unavailable.insert(key.to_string(), why);
    }
    out
}

/// `focus_blocked` digest entries: `key:reason` for every listed focus that is
/// still on its skip timer after a refusal.
pub(super) fn focus_blocked(state: &State, plan: &Value, now: GameHour) -> Vec<String> {
    let mut keys = strings(plan, "focus_path");
    keys.extend(strings(plan, "focus_fallback"));
    keys.iter()
        .filter(|k| state.skipped(now, "focus", k))
        .filter_map(|k| {
            state
                .stages
                .focus_why
                .get(k)
                .map(|why| format!("{k}:{why}"))
        })
        .collect()
}

#[cfg(test)]
mod owner_lane_tests {
    use super::*;
    use std::cell::RefCell;

    /// A game: read replies by tool, and the order tools it refuses.
    pub(crate) struct Game {
        pub calls: RefCell<Vec<(String, Value)>>,
        pub replies: HashMap<&'static str, Value>,
        pub refuse: RefCell<Vec<String>>,
        /// the focus the game runs after a verified start
        pub active: RefCell<Option<String>>,
    }
    impl Tools for Game {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls.borrow_mut().push((name.into(), args.clone()));
            if args.get("request_id").is_some() {
                let key = format!(
                    "{name} {}",
                    args["focus"]
                        .as_str()
                        .or(args["doctrine"].as_str())
                        .unwrap_or("")
                );
                if self.refuse.borrow().contains(&key) {
                    return Err(crate::error::Error::new(
                        "invalid_target",
                        "the game refuses it",
                    ));
                }
                if name == "hoi4_focus_start" {
                    *self.active.borrow_mut() = args["focus"].as_str().map(str::to_string);
                }
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            let mut reply = self.replies.get(name).cloned().unwrap_or_else(|| json!({}));
            if name == "hoi4_focus_completed" {
                reply["active_key"] = json!(*self.active.borrow());
            }
            Ok(reply)
        }
    }
    pub(crate) fn sent(g: &Game, tool: &str, field: &str) -> Vec<String> {
        g.calls
            .borrow()
            .iter()
            .filter(|(n, a)| n == tool && a.get("request_id").is_some())
            .map(|(_, a)| a[field].as_str().unwrap_or("").to_string())
            .collect()
    }

    fn game() -> Game {
        Game {
            calls: RefCell::new(Vec::new()),
            replies: [
                ("hoi4_focus_completed", json!({"completed": ["root"], "active_key": null, "next_offset": null})),
                ("hoi4_focus_list", json!({"focuses": [{"key": "root"}, {"key": "long"}, {"key": "short"}, {"key": "shut"}], "next_offset": null})),
                ("hoi4_focus_available", json!({"focuses": [
                    {"focus": "long", "state": "available", "days": 70},
                    {"focus": "short", "state": "available", "days": 35},
                    {"focus": "shut", "state": "unavailable", "days": 7}]})),
            ]
            .into_iter()
            .collect(),
            refuse: RefCell::new(Vec::new()),
            active: RefCell::new(None),
        }
    }

    const NOW: GameHour = 60_787_800;

    #[test]
    fn with_no_plan_row_the_focus_lane_starts_a_focus_the_tree_offers() {
        let g = game();
        let mut state = State::default();
        let out = focus_lane_inner(&mut state, &g, &json!({}), "l", NOW)
            .unwrap()
            .unwrap();
        assert!(out.contains("owner"), "{out}");
        assert_eq!(sent(&g, "hoi4_focus_start", "focus"), vec!["short"]);
    }

    #[test]
    fn a_refused_plan_focus_gets_a_substitute_and_is_never_sent_unchanged_again() {
        let g = game();
        g.refuse.borrow_mut().push("hoi4_focus_start long".into());
        let plan = json!({"focus_path": ["long"]});
        let mut state = State::default();
        // the plan's own key first (the lane's path), refused by the game
        focus_lane_inner(&mut state, &g, &plan, "l", NOW).unwrap();
        // the following days: the owner starts a substitute; the refused key waits for a
        // completion (the lane rests it, the owner holds it on the completed set)
        for day in 1..=12 {
            focus_lane_inner(&mut state, &g, &plan, "l", NOW + day * DAY).unwrap();
        }
        let starts = sent(&g, "hoi4_focus_start", "focus");
        assert!(starts.contains(&"short".to_string()), "{starts:?}");
        assert_eq!(
            starts.iter().filter(|k| *k == "long").count(),
            1,
            "{starts:?}"
        );
    }
}
