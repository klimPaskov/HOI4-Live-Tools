//! Change feed for real-time play: a watcher samples a compact view of the player's own
//! situation (the same reads the read tools serve) a few times a second, and every difference
//! between two samples becomes a typed change with a sequence number. Agents ask for the changes
//! since the last sequence they saw (`hoi4_observe`) or block until one arrives
//! (`hoi4_wait_change`), instead of re-reading whole structures to find out what happened.
//!
//! Only what the player's own screens show is used (own armies, own and adjacent state control,
//! open events, the alert row, idle slots). Nothing here sends input.
//!
//! Besides the sampled kinds, the server notes what its executor did or judged (`Feed::note`):
//! `autopilot_action`, `autopilot_stopped`, `autopilot_step_failed`, and from the standing plan's
//! strategy layer (`crate::plan_run` step 0) `goal_reached` and `goal_at_risk` (urgent, when the
//! goal status changes), `checkpoint_missed` (urgent: a dated checkpoint's musts failed),
//! `contingency_triggered` (urgent) and `phase_changed` (urgent only when the new phase asks
//! for a revision); [`PLAN_KINDS`] lists them.
use serde_json::{json, Value};

/// The plan's goal predicates all hold (detail: status, why, game_hour).
pub const GOAL_REACHED: &str = "goal_reached";
/// A goal fail predicate holds, or the deadline is near or past with the goal not reached.
pub const GOAL_AT_RISK: &str = "goal_at_risk";
/// A dated checkpoint came and one of its musts is false (detail: checkpoint, by, failed, else).
pub const CHECKPOINT_MISSED: &str = "checkpoint_missed";
/// The active plan phase changed (detail: from, to, reason, revise_on_enter).
pub const PHASE_CHANGED: &str = "phase_changed";
/// A contingency's trigger held (detail: contingency, reason, phase, overrides, revise).
pub const CONTINGENCY_TRIGGERED: &str = "contingency_triggered";
/// A `construction_plan` item was given up after failing (detail: item, building, tries, why,
/// next).
pub const CONSTRUCTION_BLOCKED: &str = "construction_item_blocked";
/// A driven army stayed below the war supply floor and the executor's own supply levers did not
/// lift it (detail: army, state, supply, days, levers, next).
pub const ARMY_OUT_OF_SUPPLY: &str = "army_out_of_supply";
/// The executor found nothing left to do in a game still paused (the opening's orders are
/// given: armies, lines, research, production, construction): the player may unpause
/// (detail: game_hour, actions).
pub const SETUP_COMPLETE: &str = "setup_complete";
/// The operational judge (plan_judge.rs) found an executing operation behind its plan's own
/// schedule with the existing rules unable to help in time (row: schema, kind, state
/// raised|updated|cleared, operation, verdict, severity, game_hour, since_hour, day, checkpoint,
/// summary, evidence, source).
pub const OPERATION_FAILING: &str = "operation_failing";
/// Formations of an executing operation stood two judge checks with no executable order (same row
/// shape as `operation_failing`).
pub const OPERATION_STALLED_ORDERS: &str = "operation_stalled_orders";
/// The change kinds the standing plan's strategy layer notes.
pub const PLAN_KINDS: [&str; 9] = [
    GOAL_REACHED,
    GOAL_AT_RISK,
    CHECKPOINT_MISSED,
    PHASE_CHANGED,
    CONTINGENCY_TRIGGERED,
    CONSTRUCTION_BLOCKED,
    ARMY_OUT_OF_SUPPLY,
    OPERATION_FAILING,
    OPERATION_STALLED_ORDERS,
];
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Changes kept for late readers; older ones are dropped (the reply says how many were missed).
const KEEP: usize = 1024;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Army {
    pub divisions: i64,
    pub state: Option<i64>,
    pub executing: bool,
    pub organisation: Option<f64>,
    pub supply: Option<f64>,
}

/// The compact view. A field read failed this sample keeps its previous value (`merge`), so a
/// torn read never shows up as a change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Compact {
    pub hour: Option<i64>,
    pub date: Option<String>,
    pub paused: Option<bool>,
    pub events: Option<BTreeSet<String>>,
    pub peace_open: Option<bool>,
    pub armies: Option<BTreeMap<String, Army>>,
    pub hostile: Option<BTreeSet<String>>,
    pub occupied_own: Option<BTreeSet<i64>>,
    pub enemy_adjacent: Option<BTreeSet<i64>>,
    pub alerts: Option<BTreeSet<String>>,
    pub idle_research: Option<usize>,
    pub focus: Option<Option<String>>,
    pub civ_idle: Option<i64>,
    /// Provinces of own states another country holds (from the own-tag states read).
    pub own_provinces_lost: Option<BTreeSet<i64>>,
    /// Armies whose surroundings are mostly held by others (hoi4_armies threat).
    pub at_risk: Option<BTreeSet<String>>,
    /// seat 294: enemies the game flags as capitulated (hoi4_wars `wars.capitulated`).
    pub capitulated: Option<BTreeSet<String>>,
    /// Enemies still fighting with land (hoi4_wars `wars.fighting`).
    /// (in the read's order: the war's leaders come first, e.g. ENG, FRA, then the dominions)
    pub fighting: Option<Vec<String>>,
    /// Enemy tag -> the game's own country name (hoi4_wars rows), for the words of a change.
    pub enemy_names: Option<BTreeMap<String, String>>,
    /// builder 241: armies that went out of the read and are not back yet (volunteers in transit:
    /// pr193a read Legion Condor "created" on 1936.06.02 and again on 08.03, the day it stood in
    /// Spain after 13 days in no list); one that comes back is `army_back`, not `army_created`.
    pub left: BTreeSet<String>,
}

fn state_ids(v: &Value) -> BTreeSet<i64> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_i64().or_else(|| x["state_id"].as_i64()))
                .collect()
        })
        .unwrap_or_default()
}

/// Reads by tool name; a missing or failed read is `None`.
#[derive(Default)]
pub struct Reads {
    pub overview: Option<Value>,
    pub events: Option<Value>,
    pub armies: Option<Value>,
    pub supply: Option<Value>,
    pub wars: Option<Value>,
    pub alerts: Option<Value>,
    pub research: Option<Value>,
    pub focus: Option<Value>,
    pub economy: Option<Value>,
    /// hoi4_states for the own tag.
    pub states: Option<Value>,
}

impl Compact {
    pub fn from_reads(r: &Reads) -> Self {
        let mut c = Compact::default();
        if let Some(o) = &r.overview {
            c.hour = o["date"]["raw"].as_i64();
            c.date = o["date"]["text"].as_str().map(str::to_string);
            c.paused = o["paused"].as_bool();
        }
        if let Some(e) = &r.events {
            c.events = e["events"].as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x["event"].as_str().map(str::to_string))
                    .collect()
            });
            c.peace_open = e["peace_conference_open"].as_bool();
        }
        if let Some(a) = &r.armies {
            if let Some(list) = a["armies"].as_array() {
                let condition: BTreeMap<String, (Option<f64>, Option<f64>)> = r
                    .supply
                    .as_ref()
                    .and_then(|s| s["armies"].as_array())
                    .map(|rows| {
                        rows.iter()
                            .filter_map(|x| {
                                Some((
                                    x["army"].as_str()?.to_string(),
                                    (
                                        x["organisation_mean"].as_f64(),
                                        x["supply_percent_mean"].as_f64(),
                                    ),
                                ))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                c.armies = Some(
                    list.iter()
                        .filter_map(|x| {
                            let name = x["army"].as_str()?.to_string();
                            let (organisation, supply) =
                                condition.get(&name).copied().unwrap_or((None, None));
                            Some((
                                name,
                                Army {
                                    divisions: x["division_count"].as_i64().unwrap_or(0),
                                    state: x["main_state"].as_i64(),
                                    executing: x["plan_executing"] == json!(true),
                                    organisation,
                                    supply,
                                },
                            ))
                        })
                        .collect(),
                );
            }
        }
        if let Some(w) = &r.wars {
            c.hostile = w["hostile_tags"].as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().or_else(|| x["tag"].as_str()).map(str::to_string))
                    .collect()
            });
            c.occupied_own = Some(state_ids(&w["occupied_own_states"]));
            c.enemy_adjacent = Some(state_ids(&w["enemy_held_adjacent_states"]));
            let tags = |v: &Value| -> Option<BTreeSet<String>> {
                v.as_array().map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
            };
            c.capitulated = tags(&w["wars"]["capitulated"]);
            c.fighting = w["wars"]["fighting"].as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            });
            c.enemy_names = w["wars"]["wars"].as_array().map(|rows| {
                rows.iter()
                    .filter_map(|r| {
                        let tag = r["enemy"]["tag"].as_str()?;
                        let name = r["enemy"]["name"].as_str().unwrap_or(tag);
                        Some((tag.to_string(), name.to_string()))
                    })
                    .collect()
            });
        }
        if let Some(a) = &r.alerts {
            c.alerts = a["alerts"].as_array().map(|list| {
                list.iter()
                    .filter_map(|x| {
                        x["alert"]
                            .as_str()
                            .map(str::to_string)
                            .or_else(|| x["frame"].as_i64().map(|f| format!("frame_{f}")))
                    })
                    .collect()
            });
        }
        if let Some(rs) = &r.research {
            c.idle_research = rs["slots"]
                .as_array()
                .map(|s| s.iter().filter(|x| x["researching"].is_null()).count());
        }
        if let Some(f) = &r.focus {
            c.focus = Some(f["active_key"].as_str().map(str::to_string));
        }
        if let Some(e) = &r.economy {
            c.civ_idle = e["civilian_factories_idle"].as_i64();
        }
        if let Some(st) = &r.states {
            // Only states the player owns: a state of the enemy the player now controls is
            // listed too, and its "held by others" are the provinces the player has taken from
            // their owner (the feed called each capture an own province lost; live 15 Nov 2026).
            let me = r
                .overview
                .as_ref()
                .and_then(|o| o["player"].as_str())
                .map(str::to_string);
            c.own_provinces_lost = Some(
                st["states"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|row| match (&me, row["owner"].as_str()) {
                        (Some(me), Some(owner)) => owner == me,
                        _ => true,
                    })
                    .flat_map(|row| {
                        row["provinces_held_by_others"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default()
                    })
                    .filter_map(|p| p["province"].as_i64())
                    .collect(),
            );
        }
        if let Some(a) = &r.armies {
            let rows = a["armies"].as_array().cloned().unwrap_or_default();
            if rows.iter().any(|x| x.get("threat").is_some()) {
                c.at_risk = Some(
                    rows.iter()
                        .filter(|x| x["threat"]["encirclement_risk"] == json!(true))
                        .filter_map(|x| x["army"].as_str().map(str::to_string))
                        .collect(),
                );
            }
        }
        c
    }
    /// Fields this sample could not read keep the previous sample's value.
    pub fn merge(self, prev: &Compact) -> Compact {
        let mut left = prev.left.clone();
        if let (Some(a), Some(b)) = (&prev.armies, &self.armies) {
            left.extend(a.keys().filter(|n| !b.contains_key(*n)).cloned());
            left.retain(|n| !b.contains_key(n));
        }
        macro_rules! keep {
            ($($f:ident),*) => { Compact { $($f: self.$f.or_else(|| prev.$f.clone()),)* left } };
        }
        keep!(
            hour,
            date,
            paused,
            events,
            peace_open,
            armies,
            hostile,
            occupied_own,
            enemy_adjacent,
            alerts,
            idle_research,
            focus,
            civ_idle,
            own_provinces_lost,
            at_risk,
            capitulated,
            fighting,
            enemy_names
        )
    }
    pub fn brief(&self) -> Value {
        json!({"date": self.date, "paused": self.paused,
            "open_events": self.events.as_ref().map(|e| e.iter().collect::<Vec<_>>()),
            "at_war_with": self.hostile.as_ref().map(|h| h.iter().collect::<Vec<_>>()),
            "own_states_occupied": self.occupied_own.as_ref().map(|s| s.iter().collect::<Vec<_>>()),
            "own_provinces_held_by_others": self.own_provinces_lost.as_ref().map(|s| s.iter().collect::<Vec<_>>()),
            "armies_at_risk": self.at_risk.as_ref().map(|s| s.iter().collect::<Vec<_>>()),
            "enemies_capitulated": self.capitulated.as_ref().map(|s| s.iter().collect::<Vec<_>>()),
            "armies": self.armies.as_ref().map(|a| a.len()),
            "idle_research_slots": self.idle_research,
            "focus": self.focus,
            "civilian_factories_idle": self.civ_idle})
    }
}

/// Thresholds below which an army's condition is reported (absolute organisation, supply %).
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub organisation: f64,
    pub supply: f64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            organisation: 20.0,
            supply: 30.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub kind: &'static str,
    pub urgent: bool,
    pub detail: Value,
}
fn change(kind: &'static str, urgent: bool, detail: Value) -> Change {
    Change {
        kind,
        urgent,
        detail,
    }
}

/// What differs between two samples. The first sample (no previous one) reports nothing.
pub fn diff(prev: &Compact, cur: &Compact, limits: Limits) -> Vec<Change> {
    let mut out = Vec::new();
    if let (Some(a), Some(b)) = (prev.paused, cur.paused) {
        if a != b {
            out.push(change("paused_changed", true, json!({"paused": b})));
        }
    }
    if let (Some(a), Some(b)) = (&prev.events, &cur.events) {
        for e in b.difference(a) {
            out.push(change("event_opened", true, json!({"event": e})));
        }
        for e in a.difference(b) {
            out.push(change("event_closed", false, json!({"event": e})));
        }
    }
    if let (Some(false), Some(true)) = (prev.peace_open, cur.peace_open) {
        out.push(change(
            "peace_conference_opened",
            true,
            json!({"text": "A peace conference opens: the victors make their demands"}),
        ));
    }
    if let (Some(true), Some(false)) = (prev.peace_open, cur.peace_open) {
        out.push(change(
            "peace_conference_closed",
            false,
            json!({"text": "The peace conference is over"}),
        ));
    }
    if let (Some(a), Some(b)) = (&prev.capitulated, &cur.capitulated) {
        let names = cur.enemy_names.clone().unwrap_or_default();
        let name = |t: &str| names.get(t).cloned().unwrap_or_else(|| t.to_string());
        for t in b.difference(a) {
            let on: Vec<String> = cur
                .fighting
                .iter()
                .flatten()
                .filter(|x| *x != t && !b.contains(*x))
                .map(|x| name(x))
                .collect();
            let conference = cur.peace_open == Some(true);
            out.push(change(
                "enemy_capitulated",
                true,
                json!({"with": t, "name": name(t), "fighting_on": on,
                    "peace_conference": conference,
                    "text": capitulation_text(&name(t), &on, conference)}),
            ));
        }
    }
    if let (Some(a), Some(b)) = (&prev.hostile, &cur.hostile) {
        for t in b.difference(a) {
            out.push(change("war_started", true, json!({"with": t})));
        }
        for t in a.difference(b) {
            out.push(change("war_ended", true, json!({"with": t})));
        }
    }
    if let (Some(a), Some(b)) = (&prev.own_provinces_lost, &cur.own_provinces_lost) {
        for p in b.difference(a) {
            out.push(change("own_province_lost", true, json!({"province": p})));
        }
        for p in a.difference(b) {
            out.push(change(
                "own_province_regained",
                false,
                json!({"province": p}),
            ));
        }
    }
    if let (Some(a), Some(b)) = (&prev.at_risk, &cur.at_risk) {
        for n in b.difference(a) {
            out.push(change("army_encirclement_risk", true, json!({"army": n})));
        }
        for n in a.difference(b) {
            out.push(change(
                "army_encirclement_cleared",
                false,
                json!({"army": n}),
            ));
        }
    }
    if let (Some(a), Some(b)) = (&prev.occupied_own, &cur.occupied_own) {
        for s in b.difference(a) {
            out.push(change("own_state_lost", true, json!({"state_id": s})));
        }
        for s in a.difference(b) {
            out.push(change("own_state_regained", false, json!({"state_id": s})));
        }
    }
    if let (Some(a), Some(b)) = (&prev.enemy_adjacent, &cur.enemy_adjacent) {
        for s in a.difference(b) {
            out.push(change(
                "enemy_state_taken_or_left",
                false,
                json!({"state_id": s}),
            ));
        }
        for s in b.difference(a) {
            out.push(change(
                "enemy_state_now_adjacent",
                false,
                json!({"state_id": s}),
            ));
        }
    }
    if let (Some(a), Some(b)) = (&prev.armies, &cur.armies) {
        for (name, now) in b {
            let Some(was) = a.get(name) else {
                let kind = if prev.left.contains(name) {
                    "army_back"
                } else {
                    "army_created"
                };
                out.push(change(
                    kind,
                    false,
                    json!({"army": name, "divisions": now.divisions, "state": now.state}),
                ));
                continue;
            };
            if was.state != now.state {
                out.push(change(
                    "army_moved",
                    false,
                    json!({"army": name, "from_state": was.state, "to_state": now.state}),
                ));
            }
            if was.divisions != now.divisions {
                out.push(change(
                    "army_size_changed",
                    now.divisions < was.divisions,
                    json!({"army": name, "from": was.divisions, "to": now.divisions}),
                ));
            }
            if was.executing && !now.executing {
                out.push(change("army_plan_stopped", false, json!({"army": name})));
            }
            let crossed = |w: Option<f64>, n: Option<f64>, limit: f64| matches!((w, n), (Some(w), Some(n)) if w >= limit && n < limit);
            if crossed(was.organisation, now.organisation, limits.organisation) {
                out.push(change(
                    "army_organisation_low",
                    true,
                    json!({"army": name, "organisation": now.organisation}),
                ));
            }
            if crossed(was.supply, now.supply, limits.supply) {
                out.push(change(
                    "army_supply_low",
                    true,
                    json!({"army": name, "supply_percent": now.supply}),
                ));
            }
        }
        for name in a.keys().filter(|n| !b.contains_key(*n)) {
            out.push(change("army_gone", true, json!({"army": name})));
        }
    }
    if let (Some(a), Some(b)) = (&prev.alerts, &cur.alerts) {
        for x in b.difference(a) {
            out.push(change("alert_raised", false, json!({"alert": x})));
        }
        for x in a.difference(b) {
            out.push(change("alert_cleared", false, json!({"alert": x})));
        }
    }
    if let (Some(a), Some(b)) = (prev.idle_research, cur.idle_research) {
        if b > a {
            out.push(change(
                "research_slot_idle",
                false,
                json!({"idle_slots": b}),
            ));
        }
    }
    if let (Some(Some(f)), Some(None)) = (&prev.focus, &cur.focus) {
        out.push(change("focus_finished", false, json!({"focus": f})));
    }
    if let (Some(a), Some(b)) = (prev.civ_idle, cur.civ_idle) {
        if a == 0 && b > 0 {
            out.push(change("civilian_factories_idle", false, json!({"idle": b})));
        }
    }
    out
}

/// Plain words for an enemy's capitulation (seat 294). A capitulation inside a war that goes on
/// opens no peace conference: the game holds one only when a whole side of a war is out (1.20.1;
/// measured in t5a, pr193c, w215a: POL, HOL, BEL and LUX capitulated, stayed enemies, and no
/// conference opened while ENG and FRA fought on). The land stays occupied, its owner unchanged.
pub fn capitulation_text(name: &str, fighting_on: &[String], conference: bool) -> String {
    if conference {
        return format!("{name} has capitulated and a peace conference opens");
    }
    match fighting_on.len() {
        0 => format!("{name} has capitulated; a peace conference follows when its war ends"),
        n => {
            let shown: Vec<&str> = fighting_on.iter().take(2).map(String::as_str).collect();
            let who = match (n, shown.as_slice()) {
                (1, [a]) => (*a).to_string(),
                (2, [a, b]) => format!("{a} and {b}"),
                (_, [a, b]) => format!("{a}, {b} and {} more", n - 2),
                _ => format!("{n} countries"),
            };
            format!(
                "{name} has capitulated; its land stays under occupation while {who} fight on, so there is no peace conference yet"
            )
        }
    }
}

struct Entry {
    seq: u64,
    hour: Option<i64>,
    date: Option<String>,
    change: Change,
}

/// The change log shared by the watcher and the observe/wait tools.
pub struct Feed {
    inner: Mutex<FeedState>,
    changed: Condvar,
}
struct FeedState {
    entries: VecDeque<Entry>,
    next: u64,
    last: Option<Compact>,
    /// What the game lists as actionable and is still open, with the executor rule that owns
    /// each item (written by the executor's alert rule, plan_manage.rs).
    omissions: Option<Value>,
    /// The executor's turns per lane (written with the omissions): how often each lane was
    /// offered a turn, when last, and whether it ever said anything.
    lane_turns: Option<Value>,
    samples: u64,
    sampled_at: Option<Instant>,
}
impl Default for Feed {
    fn default() -> Self {
        Self {
            inner: Mutex::new(FeedState {
                entries: VecDeque::new(),
                next: 1,
                last: None,
                omissions: None,
                lane_turns: None,
                samples: 0,
                sampled_at: None,
            }),
            changed: Condvar::new(),
        }
    }
}

/// The process-wide feed (one owned game per server).
pub fn feed() -> &'static Feed {
    static FEED: OnceLock<Feed> = OnceLock::new();
    FEED.get_or_init(Feed::default)
}

impl Feed {
    /// Add one sample; returns how many changes it produced.
    pub fn push(&self, sample: Compact, limits: Limits) -> usize {
        let Ok(mut s) = self.inner.lock() else {
            return 0;
        };
        let merged = match &s.last {
            Some(prev) => sample.merge(prev),
            None => sample,
        };
        let changes = match &s.last {
            Some(prev) => diff(prev, &merged, limits),
            None => Vec::new(),
        };
        let n = changes.len();
        for c in changes {
            let seq = s.next;
            s.next += 1;
            let (hour, date) = (merged.hour, merged.date.clone());
            s.entries.push_back(Entry {
                seq,
                hour,
                date,
                change: c,
            });
            if s.entries.len() > KEEP {
                s.entries.pop_front();
            }
        }
        s.last = Some(merged);
        s.samples += 1;
        s.sampled_at = Some(Instant::now());
        drop(s);
        if n > 0 {
            self.changed.notify_all();
        }
        n
    }

    fn reply(
        s: &FeedState,
        since: u64,
        kinds: &[String],
        urgent_only: bool,
        limit: usize,
    ) -> Value {
        let oldest = s.entries.front().map_or(s.next, |e| e.seq);
        let wanted = |e: &&Entry| {
            e.seq > since
                && (kinds.is_empty() || kinds.iter().any(|k| k == e.change.kind))
                && (!urgent_only || e.change.urgent)
        };
        let rows: Vec<Value> = s
            .entries
            .iter()
            .filter(wanted)
            .take(limit)
            .map(|e| {
                json!({"seq": e.seq, "kind": e.change.kind, "urgent": e.change.urgent,
                    "date": e.date, "game_hour": e.hour, "detail": e.change.detail})
            })
            .collect();
        let more = s
            .entries
            .iter()
            .filter(wanted)
            .count()
            .saturating_sub(rows.len());
        json!({
            "seq": s.next - 1,
            "changes": rows,
            "more": more,
            "missed": since + 1 < oldest && since > 0,
            "now": s.last.as_ref().map(|c| {
                let mut brief = c.brief();
                brief["omissions"] = s.omissions.clone().unwrap_or(json!([]));
                if let Some(turns) = &s.lane_turns {
                    brief["lane_turns"] = turns.clone();
                }
                brief
            }),
            "watcher": {"samples": s.samples,
                "last_sample_ms_ago": s.sampled_at.map(|t| t.elapsed().as_millis() as u64)},
        })
    }

    /// Changes after `since` (0: none, just the current brief and sequence).
    pub fn observe(&self, since: u64, kinds: &[String], urgent_only: bool, limit: usize) -> Value {
        match self.inner.lock() {
            Ok(s) => Self::reply(&s, since, kinds, urgent_only, limit),
            Err(_) => json!({"error": "feed unavailable"}),
        }
    }

    /// Block until a matching change after `since` exists or `timeout` passes.
    pub fn wait(
        &self,
        since: u64,
        kinds: &[String],
        urgent_only: bool,
        timeout: Duration,
        limit: usize,
    ) -> Value {
        let deadline = Instant::now() + timeout;
        let Ok(mut s) = self.inner.lock() else {
            return json!({"error": "feed unavailable"});
        };
        loop {
            let found = s.entries.iter().any(|e| {
                e.seq > since
                    && (kinds.is_empty() || kinds.iter().any(|k| k == e.change.kind))
                    && (!urgent_only || e.change.urgent)
            });
            let now = Instant::now();
            if found || now >= deadline {
                let mut v = Self::reply(&s, since, kinds, urgent_only, limit);
                v["woke_because"] = json!(if found { "change" } else { "timeout" });
                return v;
            }
            match self.changed.wait_timeout(s, deadline - now) {
                Ok((guard, _)) => s = guard,
                Err(_) => return json!({"error": "feed unavailable"}),
            }
        }
    }

    /// The open omissions (see `FeedState::omissions`); they ride in every reply's `now`.
    pub fn set_omissions(&self, omissions: Value) {
        if let Ok(mut s) = self.inner.lock() {
            s.omissions = Some(omissions);
        }
    }

    /// The executor's turns per lane (see `FeedState::lane_turns`); they ride in every `now`.
    pub fn set_lane_turns(&self, turns: Value) {
        if let Ok(mut s) = self.inner.lock() {
            s.lane_turns = Some(turns);
        }
    }

    /// A change that did not come from sampling (e.g. what the executor did).
    pub fn note(&self, kind: &'static str, urgent: bool, detail: Value) {
        let Ok(mut s) = self.inner.lock() else {
            return;
        };
        let seq = s.next;
        s.next += 1;
        let (hour, date) = s
            .last
            .as_ref()
            .map_or((None, None), |l| (l.hour, l.date.clone()));
        s.entries.push_back(Entry {
            seq,
            hour,
            date,
            change: change(kind, urgent, detail),
        });
        if s.entries.len() > KEEP {
            s.entries.pop_front();
        }
        drop(s);
        self.changed.notify_all();
    }

    pub fn running(&self) -> bool {
        self.inner.lock().map(|s| s.samples > 0).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(events: &[&str], occupied: &[i64], org: f64, state: i64) -> Compact {
        let mut armies = BTreeMap::new();
        armies.insert(
            "Army 1".to_string(),
            Army {
                divisions: 10,
                state: Some(state),
                executing: true,
                organisation: Some(org),
                supply: Some(80.0),
            },
        );
        Compact {
            hour: Some(100),
            date: Some("1936.3.1".into()),
            paused: Some(false),
            events: Some(events.iter().map(|s| s.to_string()).collect()),
            peace_open: Some(false),
            armies: Some(armies),
            hostile: Some(["ETH".to_string()].into()),
            occupied_own: Some(occupied.iter().copied().collect()),
            enemy_adjacent: Some(BTreeSet::new()),
            alerts: Some(BTreeSet::new()),
            idle_research: Some(0),
            focus: Some(Some("f".into())),
            civ_idle: Some(0),
            own_provinces_lost: Some(BTreeSet::new()),
            at_risk: Some(BTreeSet::new()),
            capitulated: None,
            fighting: None,
            enemy_names: None,
            left: BTreeSet::new(),
        }
    }
    #[test]
    fn an_army_back_in_the_read_after_days_in_none_is_not_created_again() {
        // pr193a: Legion Condor left our list on its send (1936.07.20) and stood in Spain's from
        // 08.03; the watcher reported it created twice ("raised twice" in the proof table)
        let home = sample(&[], &[], 23.0, 67);
        let mut transit = sample(&[], &[], 23.0, 67);
        transit.armies = Some(BTreeMap::new());
        let transit = transit.merge(&home);
        let gone: Vec<&str> = diff(&home, &transit, Limits::default())
            .iter()
            .map(|c| c.kind)
            .collect();
        assert_eq!(gone, vec!["army_gone"]);
        let spain = sample(&[], &[], 23.0, 171).merge(&transit);
        let kinds: Vec<&str> = diff(&transit, &spain, Limits::default())
            .iter()
            .map(|c| c.kind)
            .collect();
        assert_eq!(kinds, vec!["army_back"]);
        assert!(spain.left.is_empty());
        // a new army is still created
        let mut more = sample(&[], &[], 23.0, 171);
        more.armies.as_mut().unwrap().insert(
            "Army 2".into(),
            Army {
                divisions: 1,
                state: Some(64),
                executing: false,
                organisation: None,
                supply: None,
            },
        );
        let kinds: Vec<&str> = diff(&spain, &more.merge(&spain), Limits::default())
            .iter()
            .map(|c| c.kind)
            .collect();
        assert_eq!(kinds, vec!["army_created"]);
    }
    #[test]
    fn a_lost_province_and_a_forming_pocket_are_urgent_changes() {
        let a = sample(&[], &[], 40.0, 842);
        let mut b = sample(&[], &[], 40.0, 842);
        b.own_provinces_lost = Some([13250].into());
        b.at_risk = Some(["Army 1".to_string()].into());
        let kinds: Vec<(&str, bool)> = diff(&a, &b, Limits::default())
            .iter()
            .map(|c| (c.kind, c.urgent))
            .collect();
        assert!(kinds.contains(&("own_province_lost", true)));
        assert!(kinds.contains(&("army_encirclement_risk", true)));
        let back = diff(&b, &a, Limits::default());
        assert!(back
            .iter()
            .any(|c| c.kind == "own_province_regained" && !c.urgent));
    }
    #[test]
    fn differences_become_typed_changes_and_urgent_ones_are_marked() {
        let a = sample(&[], &[], 40.0, 842);
        let b = sample(&["news.1"], &[559], 15.0, 843);
        let kinds: Vec<(&str, bool)> = diff(&a, &b, Limits::default())
            .iter()
            .map(|c| (c.kind, c.urgent))
            .collect();
        assert!(kinds.contains(&("event_opened", true)));
        assert!(kinds.contains(&("own_state_lost", true)));
        assert!(kinds.contains(&("army_moved", false)));
        assert!(kinds.contains(&("army_organisation_low", true)));
        assert!(diff(&a, &a, Limits::default()).is_empty());
    }
    #[test]
    fn provinces_taken_from_an_enemy_state_are_not_own_provinces_lost() {
        let reads = |taken: &[i64], lost: &[i64]| Reads {
            overview: Some(json!({"player": "ITA"})),
            states: Some(json!({"states": [
                {"state_id": 550, "owner": "ITA", "controller": "ITA",
                 "provinces_held_by_others": lost.iter().map(|p| json!({"province": p, "controller": "ETH"})).collect::<Vec<_>>()},
                {"state_id": 271, "owner": "ETH", "controller": "ITA",
                 "provinces_held_by_others": taken.iter().map(|p| json!({"province": p, "controller": "ITA"})).collect::<Vec<_>>()}
            ]})),
            ..Reads::default()
        };
        let a = Compact::from_reads(&reads(&[], &[]));
        let b = Compact::from_reads(&reads(&[5010], &[]));
        assert!(diff(&a, &b, Limits::default()).is_empty());
        let c = Compact::from_reads(&reads(&[5010], &[13250]));
        let kinds: Vec<&str> = diff(&b, &c, Limits::default())
            .iter()
            .map(|c| c.kind)
            .collect();
        assert_eq!(kinds, vec!["own_province_lost"]);
    }
    #[test]
    fn an_unreadable_field_keeps_its_value_and_makes_no_change() {
        let a = sample(&["news.1"], &[], 40.0, 842);
        let mut b = sample(&[], &[], 40.0, 842);
        b.events = None;
        let merged = b.merge(&a);
        assert!(diff(&a, &merged, Limits::default()).is_empty());
    }
    /// seat 294, from pr193c (1940.06): POL capitulated inside the war ENG and FRA fight on; no
    /// conference opened. The change says so in words; a lone enemy's capitulation does not.
    #[test]
    fn a_capitulation_inside_a_war_that_goes_on_says_no_conference_in_words() {
        let wars = |cap: &[&str], fighting: &[&str]| Reads {
            wars: Some(json!({"hostile_tags": ["POL", "ENG", "FRA"],
                "wars": {"capitulated": cap, "fighting": fighting, "wars": [
                    {"enemy": {"tag": "POL", "name": "Poland"}},
                    {"enemy": {"tag": "ENG", "name": "United Kingdom"}},
                    {"enemy": {"tag": "FRA", "name": "France"}},
                    {"enemy": {"tag": "AST", "name": "Australia"}}]}})),
            events: Some(json!({"events": [], "peace_conference_open": false})),
            ..Reads::default()
        };
        let a = Compact::from_reads(&wars(&[], &["POL", "ENG", "FRA", "AST"]));
        let b = Compact::from_reads(&wars(&["POL"], &["ENG", "FRA", "AST"]));
        let out = diff(&a, &b, Limits::default());
        let c = out.iter().find(|c| c.kind == "enemy_capitulated").unwrap();
        assert!(c.urgent);
        assert_eq!(c.detail["with"], "POL");
        assert_eq!(c.detail["peace_conference"], false);
        assert_eq!(
            c.detail["text"],
            "Poland has capitulated; its land stays under occupation while United Kingdom, France and 1 more fight on, so there is no peace conference yet"
        );
        // a second sample with the same flag reports nothing again
        assert!(diff(&b, &b, Limits::default()).is_empty());
        // an unread wars block (every 7th sample) keeps the flag: no change, no repeat
        let unread = Compact::from_reads(&Reads::default()).merge(&b);
        assert!(diff(&b, &unread, Limits::default()).is_empty());
        assert_eq!(
            capitulation_text("Luxembourg", &[], false),
            "Luxembourg has capitulated; a peace conference follows when its war ends"
        );
        assert_eq!(
            capitulation_text("Luxembourg", &[], true),
            "Luxembourg has capitulated and a peace conference opens"
        );
        // the window's own open/close become words for the panel and the narrator
        let open = |o: bool| {
            Compact::from_reads(&Reads {
                events: Some(json!({"events": [], "peace_conference_open": o})),
                ..Reads::default()
            })
        };
        let kinds = |a: bool, b: bool| {
            diff(&open(a), &open(b), Limits::default())
                .into_iter()
                .map(|c| c.kind)
                .collect::<Vec<_>>()
        };
        assert_eq!(kinds(false, true), ["peace_conference_opened"]);
        assert_eq!(kinds(true, false), ["peace_conference_closed"]);
    }

    #[test]
    fn a_wake_player_row_carries_rule_message_and_last_refusal_whole() {
        // the companion reads these fields from feed.jsonl (the supervisor writes the observe
        // rows as they are): the alarm rides whole as the row's detail
        let feed = Feed::default();
        let alarm = json!({"code": "wake_player", "rule": "needs_rule",
            "reason": "refusal_without_rule:fact:hoi4_x {}", "message": "held",
            "evidence": {"tool": "hoi4_x", "args": {}, "last_refusal": "refused_by_game_check"}});
        feed.note("wake_player", true, alarm.clone());
        let row = &feed.observe(0, &[], false, 50)["changes"][0];
        assert_eq!(row["kind"], "wake_player");
        assert_eq!(row["detail"], alarm);
        for key in ["rule", "reason", "message"] {
            assert!(row["detail"][key].is_string(), "{key}");
        }
        assert!(row["detail"]["evidence"]["last_refusal"].is_string());
    }
    #[test]
    fn observe_returns_changes_after_a_sequence_and_wait_wakes_on_a_change() {
        let feed = Feed::default();
        feed.push(sample(&[], &[], 40.0, 842), Limits::default());
        assert_eq!(
            feed.observe(0, &[], false, 50)["changes"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        feed.push(sample(&["news.1"], &[], 40.0, 842), Limits::default());
        let v = feed.observe(0, &[], false, 50);
        assert_eq!(v["changes"][0]["kind"], "event_opened");
        let seq = v["seq"].as_u64().unwrap();
        assert_eq!(
            feed.observe(seq, &[], false, 50)["changes"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
        std::thread::scope(|s| {
            let waiter = s.spawn(|| feed.wait(seq, &[], true, Duration::from_secs(5), 50));
            crate::phase::sleep(Duration::from_millis(50));
            feed.push(sample(&["news.1"], &[559], 40.0, 842), Limits::default());
            let v = waiter.join().unwrap();
            assert_eq!(v["woke_because"], "change");
            assert_eq!(v["changes"][0]["kind"], "own_state_lost");
        });
        let t = Instant::now();
        let v = feed.wait(
            feed.observe(0, &[], false, 1)["seq"].as_u64().unwrap(),
            &[],
            false,
            Duration::from_millis(100),
            10,
        );
        assert_eq!(v["woke_because"], "timeout");
        assert!(t.elapsed() >= Duration::from_millis(100));
    }
    #[test]
    fn plan_kinds_are_noted_and_filtered_like_sampled_ones() {
        let feed = Feed::default();
        feed.push(sample(&[], &[], 40.0, 842), Limits::default());
        for kind in PLAN_KINDS {
            feed.note(kind, kind != PHASE_CHANGED, json!({"kind": kind}));
        }
        let kinds = vec![CHECKPOINT_MISSED.to_string()];
        let v = feed.observe(0, &kinds, false, 50);
        assert_eq!(v["changes"].as_array().unwrap().len(), 1);
        assert_eq!(v["changes"][0]["urgent"], true);
        assert_eq!(v["changes"][0]["date"], "1936.3.1");
        let urgent = feed.observe(0, &[], true, 50);
        assert_eq!(
            urgent["changes"].as_array().unwrap().len(),
            PLAN_KINDS.len() - 1
        );
        assert_eq!(
            PLAN_KINDS.iter().collect::<BTreeSet<_>>().len(),
            PLAN_KINDS.len()
        );
    }
}
