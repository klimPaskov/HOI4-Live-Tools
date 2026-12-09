//! M1 obliged response (coordinator 6, 6 Dec 2026, CUMULATIVE-IMPROVEMENT-1206.md): an open
//! monitor issue is owed an answer. Each finding class has an ordered responder chain and a
//! deadline in game days by severity; every time the deadline passes with the issue still open
//! the next responder in the chain is run (the last one repeats). "parked", "cannot" and a held
//! lane are not terminal: the engine tracks the issue itself, not the lane's answer.
//!
//! Responders (generic: keyed by finding class, never by tag, state or date):
//!   lane:<name>   the executor lane runs NOW, past its holds (opening, war hold, once-a-day);
//!                 the lane decides from the game state what to do (war: every controller of an
//!                 own state is an enemy to fight, the nearest uncommitted formation answers;
//!                 formations: the nearest uncommitted divisions)
//!   revise        a stage request through continuous planning (plan_stage::ask)
//!   player        a wake_player row with the issue's packet
//!   stop_attack:  (losing exchange) the attacking army's offensive is cleared through the war
//!                 lane's fallback order; the lane is told by `State::oblige.stop` (read by the
//!                 war step before any offensive)
//!
//! Idle capacity is not obliged here: an issue the monitor classes `idling` (unspent pools,
//! ready divisions, wings and fleets without a mission, ...) is answered the moment it is seen
//! by its lane's own chooser (`idle_capacity` in plan_run.rs), with no deadline and no chain.
//! This table holds only real problems: enemy on own soil, a losing attack, a blocked plan.
//!
//! Plan key `obliged` (optional, data-driven; the defaults below apply without it):
//!   {"off"?: true, "deadline_days"?: {"high": 2, "medium": 7},
//!    "classes"?: {"<class prefix>": ["lane:war", "revise", "player"], ...}}
//! Every obliged step is written to RUN/issue_outcomes.jsonl as outcome `obliged:<responder>`.
use super::GameHour;
use super::DAY;
use serde_json::{json, Value};
use std::collections::HashMap;

/// Default chains, the most specific prefix first. A class not listed gets
/// ["lane:<its own lane>", "revise", "player"].
const DEFAULT_CHAINS: &[(&str, &[&str])] = &[
    // enemy on own soil: the war step answers with the nearest uncommitted formation
    ("own_state_enemy_held", &["lane:war", "revise", "player"]),
    (
        "threatened_state_undefended",
        &["lane:war", "lane:formations", "player"],
    ),
    (
        "front_without_divisions",
        &["lane:war", "lane:formations", "player"],
    ),
    // losing exchange: stop that attack first
    ("losing_exchange", &["stop_attack", "lane:war", "player"]),
    ("battle_being_lost", &["stop_attack", "lane:war", "player"]),
    (
        "attacking_exhausted",
        &["stop_attack", "lane:war", "player"],
    ),
];
const DEFAULT_HIGH_DAYS: i64 = 2;
const DEFAULT_MEDIUM_DAYS: i64 = 7;

#[derive(Default)]
pub(super) struct Oblige {
    /// issue id -> (game hour first seen open, responders already run)
    seen: HashMap<String, (GameHour, usize)>,
    /// armies whose offensive an obliged stop_attack stops (read by the war step)
    pub(super) stop: Vec<String>,
    /// enemy on own soil obliged: until then the war step retakes own land even in a defend
    /// posture (a hold phase that "retakes nothing")
    pub(super) soil_until: Option<GameHour>,
    /// idle capacity answered: issue id -> the monitor state it was answered in (an issue that
    /// comes back `recurring` after the answer is a new appearance)
    pub(super) idle_seen: HashMap<String, String>,
}

/// The finding class whose responder obliges the war step to retake own land.
pub(super) const SOIL_CLASS: &str = "own_state_enemy_held";
/// How long an obliged retake or stop holds (game hours).
pub(super) const OBLIGED_HOLD: GameHour = 7 * DAY;

impl Oblige {
    /// An enemy on own soil was obliged recently: retakes go ahead whatever the posture.
    pub(super) fn soil(&self, now: GameHour) -> bool {
        self.soil_until.is_some_and(|u| now < u)
    }
}

/// One obliged step due now.
#[derive(Debug, PartialEq)]
pub(super) struct Duty {
    pub id: String,
    pub class: String,
    pub responder: String,
    pub step: usize,
    pub evidence: Value,
}

/// The finding class of an issue: its `code`, else its key without the monitor's wrappers
/// (`lane_wait_outlived:`, `issue:`) and without the instance after the first ':'.
pub(super) fn class_of(issue: &Value) -> String {
    let mut key = issue["key"].as_str().unwrap_or_default();
    for wrapper in ["lane_wait_outlived:", "issue:"] {
        while let Some(rest) = key.strip_prefix(wrapper) {
            key = rest;
        }
    }
    let base = key.split(':').next().unwrap_or_default();
    if !base.is_empty() {
        return base.to_string();
    }
    issue["code"].as_str().unwrap_or_default().to_string()
}

/// The responder chain of a class: the plan's `obliged.classes` (longest matching prefix), the
/// defaults, else the issue's own lane, a revision, the player.
pub(super) fn chain(plan: &Value, class: &str, lane: Option<&str>) -> Vec<String> {
    if let Some(map) = plan["obliged"]["classes"].as_object() {
        if let Some((_, v)) = map
            .iter()
            .filter(|(k, _)| class.starts_with(k.as_str()))
            .max_by_key(|(k, _)| k.len())
        {
            let out: Vec<String> = v
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if !out.is_empty() {
                return out;
            }
        }
    }
    if let Some((_, c)) = DEFAULT_CHAINS
        .iter()
        .filter(|(k, _)| class.starts_with(k))
        .max_by_key(|(k, _)| k.len())
    {
        return c.iter().map(|s| s.to_string()).collect();
    }
    let mut out = Vec::new();
    if let Some(l) = lane.filter(|l| !l.is_empty()) {
        out.push(format!("lane:{}", super::plan_issues::executor_lane(l)));
    }
    out.push("revise".into());
    out.push("player".into());
    out
}

/// The deadline of a severity in game hours (None: low severity is never obliged).
pub(super) fn deadline(plan: &Value, severity: &str) -> Option<GameHour> {
    let days = &plan["obliged"]["deadline_days"];
    let d = match severity {
        "high" => days["high"].as_i64().unwrap_or(DEFAULT_HIGH_DAYS),
        "medium" => days["medium"].as_i64().unwrap_or(DEFAULT_MEDIUM_DAYS),
        _ => return None,
    };
    Some(d.max(0) * DAY)
}

impl Oblige {
    /// The obliged steps due now over the monitor's open issues. An issue is due once per
    /// deadline period after it was first seen; each period runs the next responder (the last
    /// repeats). Resolved or vanished issues are forgotten. Nothing advances here: a duty's step
    /// moves on only through [`Oblige::ran`], when its responder ran (D2, c8: the tick returns
    /// after the first duty that acts, and the other duties due that tick kept a step they never
    /// executed); a duty not reached stays due at the same step.
    pub(super) fn due(&mut self, plan: &Value, open: &[Value], now: GameHour) -> Vec<Duty> {
        if plan["obliged"]["off"] == json!(true) {
            return Vec::new();
        }
        let live: Vec<&Value> = open
            .iter()
            .filter(|i| i["state"] != json!("resolved") && !is_idle(i))
            .collect();
        self.seen
            .retain(|id, _| live.iter().any(|i| i["id"].as_str() == Some(id.as_str())));
        let mut out = Vec::new();
        for issue in live {
            let Some(id) = issue["id"].as_str() else {
                continue;
            };
            let Some(limit) = deadline(plan, issue["severity"].as_str().unwrap_or("low")) else {
                continue;
            };
            let entry = self.seen.entry(id.to_string()).or_insert((now, 0));
            let (since, done) = *entry;
            // step k is due once k+1 deadline periods have passed since first seen
            if now < since + limit * (done as GameHour + 1) {
                continue;
            }
            let class = class_of(issue);
            let responders = chain(plan, &class, issue["lane"].as_str());
            let Some(last) = responders.len().checked_sub(1) else {
                continue;
            };
            let responder = responders[done.min(last)].clone();
            out.push(Duty {
                id: id.to_string(),
                class,
                responder,
                step: done,
                evidence: json!({"key": issue["key"], "severity": issue["severity"],
                    "lane": issue["lane"], "text": issue["text"], "packet": issue["packet"]}),
            });
        }
        out
    }
}

impl Oblige {
    /// Issue `id` was first seen open at `at` (a restart or a replay that knows the monitor's
    /// `first_seen`): its deadlines run from then. A known issue keeps its own.
    #[cfg(test)]
    pub(super) fn first_seen(&mut self, id: &str, at: GameHour) {
        self.seen.entry(id.to_string()).or_insert((at, 0));
    }

    /// The responder of issue `id`'s due step ran (or was attempted and recorded): its next
    /// step falls due one deadline period later.
    pub(super) fn ran(&mut self, id: &str) {
        if let Some(e) = self.seen.get_mut(id) {
            e.1 += 1;
        }
    }
}

/// Idle capacity (the monitor's class `idling`): used at once by its lane, never obliged.
pub(super) fn is_idle(issue: &Value) -> bool {
    issue["class"] == json!("idling")
}

/// Where ready training lines deploy (the training lane): the own state nearest the danger the game
/// shows (an undefended threatened own state, else a threatened one), else the capital.
pub(super) fn deploy_state(wars: &Value) -> Option<i64> {
    let threatened = wars["threatened_own_states"].as_array();
    let pick = |undefended: bool| {
        threatened.and_then(|rows| {
            rows.iter()
                .filter(|r| !undefended || r["defended"] == json!(false))
                .find_map(|r| r["state_id"].as_i64())
        })
    };
    pick(true)
        .or_else(|| pick(false))
        .or_else(|| wars["capital_land"]["capital_state"].as_i64())
}

/// The army a losing-exchange / battle finding names (evidence fields the monitor writes), if any.
pub(super) fn army_of(evidence: &Value) -> Option<String> {
    for path in [["packet", "army"], ["packet", "attacker"]] {
        if let Some(a) = evidence[path[0]][path[1]].as_str() {
            return Some(a.to_string());
        }
    }
    let key = evidence["key"].as_str()?;
    let instance = key.rsplit(':').next()?;
    (instance != key && !instance.is_empty()).then(|| instance.to_string())
}

#[cfg(test)]
mod tests {
    //! Fixtures are issue rows
    //! of live1206b/issues_open.json and escalations.jsonl as recorded.
    use super::*;

    fn issue(id: &str, key: &str, lane: &str, severity: &str) -> Value {
        json!({"id": id, "key": key, "lane": lane, "severity": severity, "state": "open"})
    }

    #[test]
    fn classes_drop_the_monitor_wrappers_and_the_instance() {
        assert_eq!(
            class_of(&issue(
                "I1",
                "lane_wait_outlived:plan_row_no_line:anti_air_equipment",
                "production",
                "high"
            )),
            "plan_row_no_line"
        );
        assert_eq!(
            class_of(&issue(
                "I2",
                "issue:import_above_need:oil",
                "alerts",
                "high"
            )),
            "import_above_need"
        );
        assert_eq!(
            class_of(&issue("I3", "own_state_enemy_held:64", "war", "high")),
            "own_state_enemy_held"
        );
    }

    #[test]
    fn enemy_on_own_soil_runs_the_war_lane_then_a_revision_then_the_player_and_never_ends() {
        // live1206b: own_state_enemy_held x11 escalations, each "player wake", nothing obliged
        let plan = json!({});
        let open = vec![issue("I9", "own_state_enemy_held:64", "war", "high")];
        let mut o = Oblige::default();
        assert!(o.due(&plan, &open, 1000).is_empty());
        let step = |o: &mut Oblige, at: GameHour| {
            let d = o.due(&plan, &open, at).remove(0);
            o.ran(&d.id);
            d.responder
        };
        assert_eq!(step(&mut o, 1000 + 2 * DAY), "lane:war");
        assert!(o.due(&plan, &open, 1000 + 3 * DAY).is_empty());
        assert_eq!(step(&mut o, 1000 + 4 * DAY), "revise");
        assert_eq!(step(&mut o, 1000 + 6 * DAY), "player");
        assert_eq!(step(&mut o, 1000 + 8 * DAY), "player");
    }

    #[test]
    fn idle_capacity_is_never_obliged_and_real_problems_keep_their_chain() {
        let plan = json!({});
        let idle = |id: &str, key: &str, lane: &str| {
            let mut i = issue(id, key, lane, "high");
            i["class"] = json!("idling");
            i
        };
        let open = vec![
            idle("A", "experience_unspent:air", "officer_corps"),
            idle("B", "political_power_unspent", "politics"),
            idle("C", "lane_wait_outlived:deployment_ready", "training"),
            idle("D", "air_wings_without_mission", "air_plan"),
            issue("E", "losing_exchange:Armee 4", "war", "high"),
            issue("F", "decisions_available", "decisions", "medium"),
            issue("G", "victory_points_flat", "war", "low"),
        ];
        let mut o = Oblige::default();
        o.due(&plan, &open, 0);
        let first: Vec<(String, String)> = o
            .due(&plan, &open, 2 * DAY)
            .into_iter()
            .map(|d| {
                o.ran(&d.id);
                (d.id, d.responder)
            })
            .collect();
        assert_eq!(first, [("E".to_string(), "stop_attack".to_string())]);
        // medium waits its 7 days; low is never obliged
        let later: Vec<String> = o
            .due(&plan, &open, 7 * DAY)
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert!(later.contains(&"F".to_string()));
        assert!(!later.contains(&"G".to_string()));
    }

    #[test]
    fn a_duty_not_run_keeps_its_step_and_one_that_ran_moves_on() {
        // D2 (c8): two high issues due in one tick; the tick ran only the first responder
        let plan = json!({});
        let open = vec![
            issue("A", "own_state_enemy_held:188", "war", "high"),
            issue("B", "threatened_state_undefended:763", "war", "high"),
        ];
        let mut o = Oblige::default();
        o.due(&plan, &open, 0);
        let both = o.due(&plan, &open, 2 * DAY);
        assert_eq!(both.len(), 2);
        o.ran(&both[0].id);
        // B was not reached: still due at step 0, the same responder
        let next = o.due(&plan, &open, 2 * DAY + 1);
        assert_eq!(next.len(), 1);
        assert_eq!((next[0].id.as_str(), next[0].step), ("B", 0));
        assert_eq!(next[0].responder, "lane:war");
    }

    #[test]
    fn the_plan_table_overrides_and_a_resolved_issue_is_forgotten() {
        let plan = json!({"obliged": {"deadline_days": {"high": 1},
            "classes": {"own_state": ["player"]}}});
        let mut open = vec![issue("I1", "own_state_enemy_held:5", "war", "high")];
        let mut o = Oblige::default();
        o.due(&plan, &open, 0);
        assert_eq!(o.due(&plan, &open, DAY)[0].responder, "player");
        open[0]["state"] = json!("resolved");
        assert!(o.due(&plan, &open, 5 * DAY).is_empty());
        assert!(o.seen.is_empty());
    }

    // live1206b/state/1940.08.02.05.json: deployment_ready open 172 days, the training lane
    // "nothing queued this turn"; hoi4_wars of live1206b: Ermland-Masuren (5) threatened by POL
    #[test]
    fn ready_divisions_deploy_to_the_undefended_threatened_state_else_the_capital() {
        let wars = json!({"capital_land": {"capital_state": 64},
            "threatened_own_states": [
                {"state_id": 5, "defended": true, "hostile_tags": ["POL"]},
                {"state_id": 42, "defended": false, "hostile_tags": ["FRA"]}]});
        assert_eq!(deploy_state(&wars), Some(42));
        let calm = json!({"capital_land": {"capital_state": 64}, "threatened_own_states": []});
        assert_eq!(deploy_state(&calm), Some(64));
    }

    #[test]
    fn the_attacking_army_is_read_from_the_evidence() {
        let d = json!({"key": "losing_exchange:Armee 4", "packet": {}});
        assert_eq!(army_of(&d).as_deref(), Some("Armee 4"));
        assert_eq!(army_of(&json!({"key": "losing_exchange"})), None);
    }
}
