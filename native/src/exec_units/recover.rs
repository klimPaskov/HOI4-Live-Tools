//! THE RECOVERY PASS: every fault the units lane writes is read back in the same hour and
//! turned into an action with a deadline.
//!
//! Before this pass the lane wrote some thirty fault codes and no component read one back: a
//! fault was acted on only where the line that found it also acted, a refused order stayed
//! refused with its cause silenced, and an army idle at war, an operation stuck in Prepare or a
//! border below its hold need had no detector at all.
//!
//! The pass never sends an order of its own. It requests, and the owner of the object executes
//! on its next decision: the allocation re-runs (it re-assigns, holds borders, releases what an
//! owner no longer uses), the battle lines take the next objective (its `objective_out`
//! memory), a refused order's ledger entry is forgotten so its producer decides it again with
//! the cause read, and what no owner here can mend goes to the strategist as an
//! `operation_waiting` row carrying the true state.
//!
//! Each fault class and object opens one entry: the first action is taken (or the owner's own
//! in-line action is watched), the deadline set; a fault still standing at its deadline is
//! acted on again, and past `units.recovery.retries` attempts it is escalated with a loud
//! `recovery_overdue` fault row the bed verdict can fail on. Every step is one `recovery` row
//! {fault_code, object, cause, action, by, deadline, outcome}, so a bed shows every fault closed
//! or escalated (`fault_code`, not `fault`: readers that count fault rows by that field alone
//! must not count these).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::alloc::{Allocation, Task};
use super::control::SentState;
use super::core_draft::{GameHour, DAY};
use super::lane::UnitsMemory;
use super::ops::{Kind, Phase};

/// The fault classes: every code the lane writes belongs to one (or to none when the line that
/// writes it is itself the recovery, see [`class_of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// a group, front, claim or holder whose owner is gone or never came
    OwnerLost,
    /// an army or group at war with divisions and no front, arrow or task
    IdleAtWar,
    /// an offensive stands and its plan does not execute
    NotExecuting,
    /// divisions on an executing offensive that attack nothing or take no ground
    Stalled,
    /// an operation that does not leave Prepare, or a war no operation fights
    OperationStuck,
    /// a border with an enemy at war below its hold need
    BorderUncovered,
    /// an order dropped or refused, the same cause again
    OrderRefused,
    /// an objective no longer reachable, or none left
    ObjectiveGone,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Class::OwnerLost => "owner_lost",
            Class::IdleAtWar => "idle_at_war",
            Class::NotExecuting => "not_executing",
            Class::Stalled => "stalled",
            Class::OperationStuck => "operation_stuck",
            Class::BorderUncovered => "border_uncovered",
            Class::OrderRefused => "order_refused",
            Class::ObjectiveGone => "objective_gone",
        }
    }

    /// (who executes, the first action, the action at each deadline)
    fn plan(self) -> (&'static str, Action, Action) {
        match self {
            Class::OwnerLost => ("allocation", Action::Reassign, Action::Reassign),
            Class::IdleAtWar => ("allocation", Action::Watch, Action::Reassign),
            Class::NotExecuting => ("lines:execute", Action::Watch, Action::Reassign),
            Class::Stalled => ("lines:objective", Action::Watch, Action::Redraw),
            Class::OperationStuck => ("strategist", Action::Reassign, Action::Escalate),
            Class::BorderUncovered => ("allocation:hold", Action::Reassign, Action::Reassign),
            Class::OrderRefused => ("producer", Action::Watch, Action::Retry),
            Class::ObjectiveGone => ("lines:objective", Action::Redraw, Action::Redraw),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// the owner's own in-line action stands until the deadline
    Watch,
    /// the allocation re-runs this hour: it re-assigns the divisions, holds the borders and
    /// releases what no owner uses
    Reassign,
    /// the group's current objective is out: the battle lines take the next
    Redraw,
    /// the refused order's ledger entry is forgotten: its producer decides it again
    Retry,
    /// the strategist gets the true state (an `operation_waiting` row)
    Escalate,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Action::Watch => "watch_owner",
            Action::Reassign => "reassign",
            Action::Redraw => "redraw",
            Action::Retry => "retry",
            Action::Escalate => "escalate",
        }
    }
}

/// Every fault code (and the few non-fault rows that are faults in effect) and its class. None:
/// the code's own line is the recovery (supply stops, diagnostics) or another lane's.
pub fn class_of(row: &Value) -> Option<Class> {
    let kind = row["kind"].as_str().unwrap_or("");
    let chosen = row["chosen"].as_str().unwrap_or("");
    let code = match kind {
        "fault" => row["fault"].as_str().or(row["code"].as_str()).unwrap_or(""),
        "operation_waiting" if chosen == "free" => "operation_waiting",
        "defence_answer" if chosen == "deferred" => "defence_deferred",
        "operation" if chosen == "side_refused" => "side_refused",
        "operation_waiting" | "defence_answer" | "operation" => return None,
        _ => kind,
    };
    Some(match code {
        "group_untasked"
        | "group_front_without_owner"
        | "stretch_holder_grouped"
        | "group_root_holds_cover"
        | "group_root_emptied"
        | "group_root_shrank" => Class::OwnerLost,
        "army_without_front" | "front_without_offensive" | "army_idle_at_war" => Class::IdleAtWar,
        "offensive_not_executing"
        | "group_not_executing"
        | "executing_without_offensive"
        | "group_offensive_not_attached"
        | "offensive_not_drawn" => Class::NotExecuting,
        "attack_stalled"
        | "pace_short"
        | "executing_without_battle"
        | "replan_declined"
        | "execute_held"
        | "offensive_no_divisions"
        | "no_attack_funded" => Class::Stalled,
        "structure_not_formed"
        | "operation_waiting"
        | "operation_prepare_overdue"
        | "side_refused" => Class::OperationStuck,
        "hostile_border_uncovered"
        | "border_state_empty"
        | "hold_not_delivered"
        | "defence_deferred"
        | "war_due_short"
        | "border_below_hold" => Class::BorderUncovered,
        "invalid_arguments_at_emit"
        | "blocked_beside_group_plan"
        | "order_form_replaced"
        | "arrow_not_removed"
        | "refused_repeatedly" => Class::OrderRefused,
        "group_front_no_way" | "group_without_objective" => Class::ObjectiveGone,
        _ => return None,
    })
}

/// The fault's code as one name (the row kind when it is not a fault row).
fn code_of(row: &Value) -> String {
    match row["kind"].as_str() {
        Some("fault") => row["fault"]
            .as_str()
            .or(row["code"].as_str())
            .unwrap_or("fault")
            .to_string(),
        Some("operation_waiting") => "operation_waiting".into(),
        Some("defence_answer") => "defence_deferred".into(),
        Some("operation") => row["chosen"].as_str().unwrap_or("operation").to_string(),
        Some(k) => k.to_string(),
        None => "fault".into(),
    }
}

/// The object a fault names: the first of group, army, operation, stretch, state, order rule.
fn object_of(row: &Value) -> String {
    for k in [
        "group",
        "army",
        "operation",
        "stretch",
        "state",
        "row",
        "rule",
    ] {
        match &row[k] {
            Value::String(s) if !s.is_empty() => return format!("{k}:{s}"),
            Value::Number(n) => return format!("{k}:{n}"),
            _ => {}
        }
    }
    "lane".into()
}

fn cause_of(row: &Value) -> String {
    let c = ["reason", "why", "cause", "form_failed", "rule"]
        .iter()
        .find_map(|k| row[*k].as_str())
        .unwrap_or("");
    c.chars().take(200).collect()
}

/// `units.recovery`: the deadline and the attempts before a fault goes to the strategist.
#[derive(Clone, Debug, PartialEq)]
pub struct RecoverParams {
    /// game days a fault has to close after an action before the next (`units.recovery.deadline_days`);
    /// a stall's deadline is its operation's own stall days
    pub deadline_days: i64,
    /// actions on one fault before it is escalated (`units.recovery.retries`)
    pub retries: u32,
}

impl RecoverParams {
    pub fn from_plan(plan: &Value) -> RecoverParams {
        let r = &plan["units"]["recovery"];
        // one daily pass to act and one to see the act answered (as units.structure_rebuild_days)
        RecoverParams {
            deadline_days: r["deadline_days"].as_i64().unwrap_or(2).max(1),
            retries: r["retries"].as_u64().map_or(2, |x| x as u32).max(1),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    pub class: Class,
    pub fault: String,
    pub cause: String,
    pub operation: Option<String>,
    pub since: GameHour,
    pub seen: GameHour,
    pub deadline: GameHour,
    pub attempts: u32,
    pub escalated: bool,
    /// a refused order's id (its ledger entry is what a retry forgets)
    pub order: Option<String>,
}

/// The pass's memory: the open faults by (class, object) and the new detectors' clocks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recovery {
    pub open: BTreeMap<(Class, String), Open>,
    /// army -> the hour it was first seen idle at war
    pub idle_since: BTreeMap<String, GameHour>,
    /// "<ledger kind>|<code>" -> refusals counted, and the ledger keys already counted
    pub refusals: BTreeMap<String, u32>,
    pub refused_keys: BTreeSet<String>,
    /// "<ledger kind>|<code>" -> the hours of the game's refusals still inside the window
    pub refusal_hours: BTreeMap<String, Vec<GameHour>>,
    /// requests the hour made (for tests and the row): allocation re-run, objectives out, ledger keys forgotten
    pub requested: Vec<String>,
}

/// One hour: read the hour's rows and the lane's memory, run the detectors, act on the table.
pub fn run(
    mem: &mut UnitsMemory,
    armies: Option<&Value>,
    plan: &Value,
    hour: GameHour,
    at_war: bool,
    records: &mut Vec<Value>,
) {
    let mut r = std::mem::take(&mut mem.recovery);
    r.pass(mem, armies, plan, hour, at_war, records);
    mem.recovery = r;
}

impl Recovery {
    pub fn pass(
        &mut self,
        mem: &mut UnitsMemory,
        armies: Option<&Value>,
        plan: &Value,
        hour: GameHour,
        at_war: bool,
        records: &mut Vec<Value>,
    ) {
        let p = RecoverParams::from_plan(plan);
        self.requested.clear();
        let mut rows: Vec<Value> = records
            .iter()
            .filter(|x| class_of(x).is_some())
            .cloned()
            .collect();
        // the new detectors' faults are written like every other
        let found = self.detect(mem, armies, &p, hour, at_war);
        records.extend(found.iter().cloned());
        rows.extend(found);
        let mut out = Vec::new();
        for row in &rows {
            let Some(class) = class_of(row) else { continue };
            let key = (class, object_of(row));
            let op = row["operation"].as_str().map(str::to_string);
            let order = row["order"]["id"].as_str().map(str::to_string);
            let deadline = hour + self_deadline(class, op.as_deref(), mem, &p) * DAY;
            let new = !self.open.contains_key(&key);
            let e = self.open.entry(key.clone()).or_insert_with(|| Open {
                class,
                fault: code_of(row),
                cause: cause_of(row),
                operation: op.clone(),
                since: hour,
                seen: hour,
                deadline,
                attempts: 0,
                escalated: false,
                order: order.clone(),
            });
            e.seen = hour;
            if order.is_some() {
                e.order = order;
            }
            if e.operation.is_none() {
                e.operation = op;
            }
            let c = cause_of(row);
            if !c.is_empty() {
                e.cause = c;
            }
            if new {
                let (_, first, _) = class.plan();
                out.push((key, first, "opened"));
            }
        }
        // the deadlines: a fault still standing is acted on again, past the retries escalated
        for (key, e) in &mut self.open {
            if e.escalated || hour < e.deadline || hour - e.seen >= DAY {
                continue;
            }
            e.attempts += 1;
            e.deadline = hour + self_deadline(e.class, e.operation.as_deref(), mem, &p) * DAY;
            let (_, _, then) = e.class.plan();
            if e.attempts > p.retries || then == Action::Escalate {
                e.escalated = true;
                out.push((key.clone(), Action::Escalate, "overdue"));
            } else {
                out.push((key.clone(), then, "acted"));
            }
        }
        for (key, action, outcome) in out {
            self.act(mem, &key, action, outcome, hour, records);
        }
        // closed: not written again for a game day (every fault is written at least daily) AND
        // its condition cleared: an uncovered border state closes only when a division of ours
        // stands in it (a campaign: the fault stopped being written because the state was lost,
        // and the recovery closed on a state the enemy held); while it stands it stays open
        let held = |key: &(Class, String)| -> bool {
            match (
                key.0,
                key.1
                    .strip_prefix("state:")
                    .and_then(|x| x.parse::<super::world::StateId>().ok()),
            ) {
                (Class::BorderUncovered, Some(st)) if !mem.div_at.is_empty() => {
                    mem.div_at.values().any(|(now, _)| *now == Some(st))
                }
                _ => true,
            }
        };
        // NO ATTACK FUNDED CLOSES BY ITS EFFECT (a war bed: the fault stopped for a day each time the
        // cover front was released, the recovery closed 11 times and restarted its ladder while
        // the cover front took the attack's divisions back the next day): with an operation it
        // closes only when the allocation funds an attack (attackers above zero) and no cover
        // group's need is UNKNOWN; else it stays open with those inputs
        let funding = mem.alloc.as_ref().map(Allocation::attack_funding);
        let funded = |e: &Open| -> bool {
            if e.fault != "no_attack_funded" {
                return true;
            }
            match &funding {
                Some(f) => f["operation"] == false || f["funded"] == true,
                None => false,
            }
        };
        for (key, e) in self.open.iter_mut().filter(|(_, e)| hour - e.seen >= DAY) {
            if !funded(e) {
                e.seen = hour;
                records.push(json!({"kind": "recovery", "hour": hour, "class": e.class.name(), "fault_code": e.fault, "object": key.1, "cause": e.cause,
                    "action": "none", "since": e.since, "attempts": e.attempts, "outcome": "condition_standing", "funding": funding.clone().unwrap_or(json!("UNKNOWN: no allocation")),
                    "reason": "the fault row stopped but the allocation funds no attack (or a cover group's need is unknown): it stays open until attackers stand"}));
                continue;
            }
            if !held(key) {
                e.seen = hour;
                records.push(json!({"kind": "recovery", "hour": hour, "class": e.class.name(), "fault_code": e.fault, "object": key.1, "cause": e.cause,
                    "action": "none", "since": e.since, "attempts": e.attempts, "outcome": "condition_standing",
                    "reason": "the fault row stopped but no division of ours stands in the state: it stays open (a lost state is retaken by the defence)"}));
            }
        }
        let closed: Vec<(Class, String)> = self
            .open
            .iter()
            .filter(|(_, e)| hour - e.seen >= DAY)
            .map(|(k, _)| k.clone())
            .collect();
        for key in closed {
            let e = self.open.remove(&key).expect("listed");
            let (by, _, _) = e.class.plan();
            records.push(json!({"kind": "recovery", "hour": hour, "class": e.class.name(), "fault_code": e.fault, "object": key.1, "cause": e.cause,
                "action": "none", "by": by, "since": e.since, "deadline": e.deadline, "attempts": e.attempts,
                "outcome": if e.escalated { "closed_after_escalation" } else { "closed" },
                "effect": if e.fault == "no_attack_funded" { funding.clone().unwrap_or(Value::Null) } else { Value::Null },
                "reason": "the fault was not written again for a game day"}));
        }
    }

    fn act(
        &mut self,
        mem: &mut UnitsMemory,
        key: &(Class, String),
        action: Action,
        outcome: &str,
        hour: GameHour,
        records: &mut Vec<Value>,
    ) {
        let Some(e) = self.open.get(key) else { return };
        let (by, _, _) = e.class.plan();
        let done: String;
        match action {
            Action::Watch => {
                done = "the owner's own in-line action stands until the deadline".into()
            }
            Action::Reassign => {
                // a border whose holders wait for an order that never arrived: that order is
                // forgotten so its producer sends it again with the allocation's new tasks
                let forgot = match (&e.order, e.class) {
                    (Some(id), Class::BorderUncovered) => {
                        let before = mem.ledger.sent.len();
                        mem.ledger.sent.retain(|_, s| &s.order_id != id);
                        before - mem.ledger.sent.len()
                    }
                    _ => 0,
                };
                if let Some(a) = mem.alloc.as_mut() {
                    a.made_at = a.made_at.min(hour - DAY);
                    done = if forgot > 0 {
                        format!("the allocation re-runs this hour; the undelivered order {} is sent again", e.order.as_deref().unwrap_or(""))
                    } else {
                        "the allocation re-runs this hour".into()
                    };
                    self.requested.push("allocation".into());
                } else {
                    done = "no allocation yet: it runs this hour anyway".into();
                }
            }
            Action::Redraw => {
                let group = key.1.strip_prefix("group:").map(str::to_string);
                // A STALL'S OBJECTIVE GOES ONLY WHEN MORE FORCE CANNOT REACH IT (four war beds: this
                // redraw was the only answer to a short pace; the objective changed 3-7 times a war
                // while most of the group stood off its offensive): the battle lines' last force
                // read (`stall_force`) must say so; a read that sends force, holds it for supply
                // not read, or was never taken keeps the objective (UNKNOWN counts against the redraw)
                let force = group
                    .as_ref()
                    .map(|g| mem.ledger.gate.get(&format!("stall_force:{g}")).copied());
                let kept = match (e.class, force) {
                    (Class::Stalled, Some(None)) => Some("no force read was taken for this group: UNKNOWN counts against the redraw; the objective stays".to_string()),
                    (Class::Stalled, Some(Some((h, 0, n)))) => Some(format!("the force read at hour {h} holds the objective ({n} divisions sent, or supply not read): force goes before any redraw")),
                    _ => None,
                };
                match group.as_ref().and_then(|g| {
                    mem.ledger
                        .group_objective
                        .get(g)
                        .copied()
                        .map(|s| (g.clone(), s))
                }) {
                    Some(_) if kept.is_some() => {
                        done = kept.unwrap_or_default();
                        self.requested.push("force_first".into());
                    }
                    Some((g, s)) => {
                        mem.ledger
                            .objective_out
                            .entry(g.clone())
                            .or_default()
                            .insert(s, format!("recovery:{}", e.fault));
                        mem.ledger.group_objective.remove(&g);
                        done = format!(
                            "objective state {s} out: the battle lines take the next for {g}"
                        );
                        self.requested.push(format!("objective_out:{g}:{s}"));
                    }
                    None => {
                        if let Some(a) = mem.alloc.as_mut() {
                            a.made_at = a.made_at.min(hour - DAY);
                        }
                        done = "no objective of a group to take out: the allocation re-runs".into();
                        self.requested.push("allocation".into());
                    }
                }
            }
            Action::Retry => {
                let id = e.order.clone();
                let before = mem.ledger.sent.len();
                let kind = key.1.strip_prefix("rule:kind:").map(str::to_string);
                if let Some(kc) = &kind {
                    self.refusals.remove(kc);
                    self.refusal_hours.remove(kc);
                }
                mem.ledger.sent.retain(|k, s| {
                    let refused = matches!(s.state, SentState::Refused(_));
                    !(refused
                        && (id.as_deref() == Some(s.order_id.as_str())
                            || kind
                                .as_deref()
                                .is_some_and(|kc| key_matches(k, &s.state, kc))))
                });
                let n = before - mem.ledger.sent.len();
                done = format!("{n} refused ledger entries forgotten: the producer decides them again with the cause read");
                self.requested.push(format!("retry:{n}"));
            }
            Action::Escalate => {
                let state = format!(
                    "{} open since hour {} after {} actions: {}",
                    e.fault,
                    e.since,
                    e.attempts.saturating_sub(1),
                    e.cause
                );
                records.push(json!({"kind": "fault", "fault": "recovery_overdue", "code": "recovery_overdue", "hour": hour, "class": e.class.name(),
                    "object": key.1, "operation": e.operation, "reason": state}));
                if let Some(op) = &e.operation {
                    // the strategist reads operation_waiting rows per operation (planner warfacts.phases)
                    records.push(json!({"kind": "operation_waiting", "operation": op, "hour": hour, "chosen": "recovery_escalated",
                        "value": e.class.name(), "reason": state}));
                }
                done = "escalated to the strategist with the true state".into();
                self.requested.push("escalate".into());
            }
        }
        let e = &self.open[key];
        records.push(json!({"kind": "recovery", "hour": hour, "class": e.class.name(), "fault_code": e.fault, "object": key.1, "cause": e.cause,
            "action": action.name(), "by": if action == Action::Escalate { "strategist" } else { by }, "since": e.since, "deadline": e.deadline,
            "attempts": e.attempts, "outcome": outcome, "reason": done}));
    }

    /// The detectors no producer had: an army idle at war, an operation past its Prepare time,
    /// a border below its hold need, an order kind refused again and again with one cause.
    fn detect(
        &mut self,
        mem: &UnitsMemory,
        armies: Option<&Value>,
        p: &RecoverParams,
        hour: GameHour,
        at_war: bool,
    ) -> Vec<Value> {
        let mut rows = Vec::new();
        // 1. idle at war: divisions, no front or offensive of its own or of its group, a game day
        let mut idle_now = BTreeSet::new();
        if let (true, Some(b)) = (at_war, armies) {
            let group_front: BTreeSet<&str> = b["army_groups"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|g| {
                    g["plan"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|o| o["kind"] == "front")
                })
                .filter_map(|g| g["army_group"].as_str())
                .collect();
            for a in b["armies"].as_array().into_iter().flatten() {
                let Some(name) = a["army"].as_str() else {
                    continue;
                };
                let divs = a["divisions"]
                    .as_array()
                    .map_or_else(|| a["divisions"].as_u64().unwrap_or(0) as usize, Vec::len);
                let tasked = a["plan"]
                    .as_array()
                    .or(a["orders"].as_array())
                    .into_iter()
                    .flatten()
                    .any(|o| matches!(o["kind"].as_str(), Some("front" | "offensive")));
                let group = a["army_group"].as_str().or(a["group"].as_str());
                if divs == 0 || tasked || group.is_some_and(|g| group_front.contains(g)) {
                    continue;
                }
                idle_now.insert(name.to_string());
                let since = *self.idle_since.entry(name.to_string()).or_insert(hour);
                if hour - since >= DAY {
                    rows.push(json!({"kind": "fault", "fault": "army_idle_at_war", "army": name, "group": group, "hour": hour, "divisions": divs,
                        "reason": format!("at war with {divs} divisions and no front, offensive or group front for {} hours", hour - since)}));
                }
            }
        }
        self.idle_since.retain(|a, _| idle_now.contains(a));
        // 2. an operation in Prepare past its planning time (its prepare wait's latest date)
        for op in mem
            .ops
            .iter()
            .filter(|o| o.kind == Kind::Land && o.live() && o.phase == Phase::Prepare)
        {
            let days = (hour - op.phase_since) / DAY;
            if at_war && days > op.params.prepare_max_days {
                rows.push(json!({"kind": "fault", "fault": "operation_prepare_overdue", "operation": op.id, "hour": hour, "enemies": op.enemies,
                    "owns": op.owns(), "reason": format!("in Prepare {days} days, past its prepare wait of {} days", op.params.prepare_max_days)}));
            }
        }
        // 3. a border with an enemy at war (or due) below its hold need
        if let (true, Some(a)) = (at_war, mem.alloc.as_ref()) {
            let enemies: BTreeSet<&str> = mem
                .ops
                .iter()
                .filter(|o| o.live())
                .flat_map(|o| o.enemies.iter().map(String::as_str))
                .chain(mem.war_due.iter().map(String::as_str))
                .collect();
            // A TASK IS NOT A HOLDER (a live campaign: 42 holders tasked on the French border, none
            // of them there, no fault for ten days, the border state lost): a division counts where
            // it stands or where it marches to; tasked and elsewhere is its own fault, naming the
            // order it waits for, and the remedy runs
            let mut standing: BTreeMap<&str, usize> = BTreeMap::new();
            let mut absent: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for (d, t) in &a.task {
                if let Task::Hold(s) | Task::Attack(s) = t {
                    match (seg_state(s), mem.div_at.get(d)) {
                        (Some(st), Some((at, to))) if *at == Some(st) || *to == Some(st) => {
                            *standing.entry(s.as_str()).or_default() += 1
                        }
                        _ => absent.entry(s.as_str()).or_default().push(d.as_str()),
                    }
                }
            }
            for (seg, (need, _)) in &a.quota {
                let tag = seg.rsplit(':').next().unwrap_or("");
                if *need == 0 || !enemies.contains(tag) {
                    continue;
                }
                let have = standing.get(seg.as_str()).copied().unwrap_or(0)
                    + a.covered.get(seg).copied().unwrap_or(0);
                let away = absent.get(seg.as_str()).map_or(&[][..], Vec::as_slice);
                if have < *need {
                    rows.push(json!({"kind": "fault", "fault": "border_below_hold", "stretch": seg, "hour": hour, "need": need, "standing": have,
                        "tasked_absent": away.len(),
                        "reason": format!("border {seg} with an enemy at war holds {have} of its hold need {need} (standing there or marching to it; {} tasked elsewhere)", away.len())}));
                }
                if !away.is_empty() {
                    // the order the absent holders wait for: the newest ledger entry naming the stretch
                    let waits = mem
                        .ledger
                        .sent
                        .iter()
                        .filter(|(_, x)| x.cause.contains(seg.as_str()))
                        .max_by_key(|(_, x)| x.hour);
                    let order = waits.map(|(k, x)| json!({"id": x.order_id, "key": k, "cause": x.cause, "hour": x.hour, "state": format!("{:?}", x.state)}));
                    rows.push(json!({"kind": "fault", "fault": "hold_not_delivered", "stretch": seg, "hour": hour, "need": need, "standing": have,
                        "tasked_absent": away.len(), "divisions": away.iter().take(8).collect::<Vec<_>>(), "order": order,
                        "reason": format!("{} divisions tasked to hold {seg} neither stand there nor march to it; {}", away.len(),
                            waits.map_or("no order naming the stretch was sent".to_string(), |(k, x)| format!("waiting for {k} ({:?} since hour {})", x.state, x.hour)))}));
                }
            }
        }
        // 4. one order kind refused again and again with the same cause, BY THE GAME, LATELY (a
        // chain36 game: 486 faults, 423 of them the core's own same-cause hold of an order still
        // pending or refused, 63 posts that never reached the game, and every one counted for the
        // whole run, so a kind past the bound once faulted every pass after): the core's holds and
        // the posts that never ran are no answer about the order (control::may_send re-decides
        // them); a refusal counts inside the window of (retries + 1) deadlines and leaves it after
        for (k, s) in &mem.ledger.sent {
            if let SentState::Refused(code) = &s.state {
                if !game_refusal(code) {
                    continue;
                }
                if self.refused_keys.insert(format!("{k}#{}", s.order_id)) {
                    self.refusal_hours
                        .entry(format!("{}|{code}", k.rsplit('|').next().unwrap_or(k)))
                        .or_default()
                        .push(s.hour);
                }
            }
        }
        let since = hour - (p.retries as i64 + 1) * p.deadline_days * DAY;
        self.refusal_hours.retain(|_, hs| {
            hs.retain(|h| *h > since);
            !hs.is_empty()
        });
        self.refusals = self
            .refusal_hours
            .iter()
            .map(|(kc, hs)| (kc.clone(), hs.len() as u32))
            .collect();
        for (kc, n) in &self.refusals {
            if *n > p.retries {
                rows.push(json!({"kind": "fault", "fault": "refused_repeatedly", "rule": format!("kind:{kc}"), "hour": hour, "refusals": n,
                    "reason": format!("orders of kind {kc} refused {n} times with this cause")}));
            }
        }
        rows
    }
}

/// The own state of a stretch key (`<own state>:<enemy tag>`).
fn seg_state(key: &str) -> Option<super::world::StateId> {
    key.split(':').next().and_then(|s| s.parse().ok())
}

/// Whether a ledger refusal is an answer about the order (the game's, or the route's that cannot
/// carry it), not the core's own hold (same cause, stale picture, undo, budget) or a post that
/// never reached the game: only those count toward `refused_repeatedly`. Pure.
fn game_refusal(code: &str) -> bool {
    use super::control::{CORE_RULES, NEVER_RAN};
    !(CORE_RULES.contains(&code)
        || code == NEVER_RAN
        || crate::exec_rules::never_reached_game(code)
        || code.starts_with("undelivered:"))
}

/// A ledger key and state of the kind and code a `refused_repeatedly` object names.
fn key_matches(k: &str, st: &SentState, kc: &str) -> bool {
    let SentState::Refused(code) = st else {
        return false;
    };
    let kind = k.rsplit('|').next().unwrap_or(k);
    // the object is "rule:kind:<kind>|<code>" with its prefix taken off by the caller
    kc == format!("{kind}|{code}")
}

fn self_deadline(class: Class, op: Option<&str>, mem: &UnitsMemory, p: &RecoverParams) -> i64 {
    match (class, op) {
        // a stall has its operation's own stall days (the plan's stall_days)
        (Class::Stalled, Some(id)) => mem
            .ops
            .iter()
            .find(|o| o.id == id)
            .map_or(p.deadline_days, |o| o.params.breakthrough_max_days.max(1)),
        _ => p.deadline_days,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::alloc::Allocation;
    use crate::exec_units::control::Sent;
    use crate::exec_units::ops::Operation;

    const H: GameHour = 1_000 * DAY;

    fn mem_with_alloc() -> UnitsMemory {
        UnitsMemory {
            alloc: Some(Allocation {
                made_at: H,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn kinds<'a>(rows: &'a [Value], kind: &str) -> Vec<&'a Value> {
        rows.iter().filter(|r| r["kind"] == kind).collect()
    }

    fn hour(
        m: &mut UnitsMemory,
        rows: Vec<Value>,
        armies: Option<&Value>,
        plan: &Value,
        h: GameHour,
    ) -> Vec<Value> {
        let mut rows = rows;
        run(m, armies, plan, h, true, &mut rows);
        rows
    }

    /// Cut from a war bed: no_attack_funded stopped for a day each time the cover front was
    /// released, the recovery closed 11 times and the next day's cover took the attack back.
    /// It closes only by effect: an operation with attackers and no cover need UNKNOWN.
    #[test]
    fn no_attack_funded_closes_only_when_an_attack_is_funded() {
        let mut m = mem_with_alloc();
        let focus: BTreeSet<String> = ["E".to_string()].into_iter().collect();
        m.alloc.as_mut().unwrap().focus = focus.clone();
        let fault = json!({"kind": "fault", "fault": "no_attack_funded", "code": "no_attack_funded", "stretch": "s1", "tag": "E", "attackers": 0});
        let plan = json!({});
        hour(&mut m, vec![fault], None, &plan, H);
        assert_eq!(m.recovery.open.len(), 1);
        // a quiet day, nothing attacks: it stays open and says what it read
        let rows = hour(&mut m, vec![], None, &plan, H + DAY);
        let r = kinds(&rows, "recovery");
        assert!(
            r.iter()
                .any(|r| r["outcome"] == "condition_standing" && r["funding"]["attackers"] == 0),
            "{rows:?}"
        );
        assert!(
            !r.iter().any(|r| r["outcome"]
                .as_str()
                .is_some_and(|o| o.starts_with("closed"))),
            "{rows:?}"
        );
        // attackers but a cover group's need UNKNOWN: still open
        let a = m.alloc.as_mut().unwrap();
        a.task.insert("d1".into(), Task::Attack("s1".into()));
        a.cover_claim.insert("AG1".into(), (40, None, 40, 0));
        let rows = hour(&mut m, vec![], None, &plan, H + 2 * DAY);
        assert!(
            kinds(&rows, "recovery")
                .iter()
                .any(|r| r["outcome"] == "condition_standing"
                    && r["funding"]["cover_need_unknown"][0] == "AG1"),
            "{rows:?}"
        );
        // the cover need read and capped, its freed division attacking: closed, with the effect
        let a = m.alloc.as_mut().unwrap();
        a.cover_claim.insert("AG1".into(), (40, Some(13), 13, 27));
        a.cover_freed.insert("d1".into());
        let rows = hour(&mut m, vec![], None, &plan, H + 3 * DAY);
        let closed = kinds(&rows, "recovery")
            .into_iter()
            .find(|r| r["outcome"] == "closed")
            .cloned()
            .expect("closed by effect");
        assert_eq!(
            (
                closed["effect"]["attackers"].clone(),
                closed["effect"]["cover_freed_attacking"].clone()
            ),
            (json!(1), json!(1)),
            "{closed}"
        );
        assert!(m.recovery.open.is_empty());
    }

    #[test]
    fn every_unit_fault_code_has_a_class() {
        let codes = [
            "structure_not_formed",
            "offensive_not_drawn",
            "group_offensive_not_attached",
            "order_form_replaced",
            "offensive_not_executing",
            "group_not_executing",
            "attack_stalled",
            "pace_short",
            "executing_without_battle",
            "offensive_no_divisions",
            "group_front_no_way",
            "group_without_objective",
            "group_root_emptied",
            "group_root_shrank",
            "group_root_holds_cover",
            "executing_without_offensive",
            "arrow_not_removed",
            "army_without_front",
            "front_without_offensive",
            "hostile_border_uncovered",
            "border_state_empty",
            "hold_not_delivered",
            "no_attack_funded",
            "war_due_short",
            "group_untasked",
            "stretch_holder_grouped",
            "blocked_beside_group_plan",
            "invalid_arguments_at_emit",
        ];
        assert_eq!(codes.len(), 28);
        for c in codes {
            assert!(
                class_of(&json!({"kind": "fault", "fault": c})).is_some(),
                "{c}"
            );
        }
        for (k, ch) in [
            ("operation_waiting", "free"),
            ("defence_answer", "deferred"),
            ("operation", "side_refused"),
            ("execute_held", ""),
            ("replan_declined", ""),
        ] {
            assert!(class_of(&json!({"kind": k, "chosen": ch})).is_some(), "{k}");
        }
        // the pass's own rows are never read back as faults
        assert!(class_of(&json!({"kind": "fault", "fault": "recovery_overdue"})).is_none());
        assert!(class_of(&json!({"kind": "recovery"})).is_none());
        assert!(
            class_of(&json!({"kind": "operation_waiting", "chosen": "recovery_escalated"}))
                .is_none()
        );
    }

    /// The recorded close (state renamed): the uncovered-border fault stopped being written
    /// because the state was lost; the recovery stays open until a division of ours stands in it.
    #[test]
    fn replay_0714_an_uncovered_border_closes_only_when_a_division_stands_in_it() {
        let mut m = mem_with_alloc();
        m.div_at.insert("d9".into(), (Some(7), None));
        let f = json!({"kind": "fault", "fault": "border_state_empty", "state": 9, "hour": H});
        hour(&mut m, vec![f], None, &json!({}), H);
        let rows = hour(&mut m, vec![], None, &json!({}), H + DAY + 1);
        assert!(
            kinds(&rows, "recovery")
                .iter()
                .any(|r| r["outcome"] == "condition_standing"),
            "{rows:?}"
        );
        assert!(
            !kinds(&rows, "recovery").iter().any(|r| r["outcome"]
                .as_str()
                .is_some_and(|o| o.starts_with("closed"))),
            "{rows:?}"
        );
        m.div_at.insert("d9".into(), (Some(9), None));
        let rows = hour(&mut m, vec![], None, &json!({}), H + 2 * DAY + 2);
        assert!(
            kinds(&rows, "recovery").iter().any(|r| r["outcome"]
                .as_str()
                .is_some_and(|o| o.starts_with("closed"))),
            "{rows:?}"
        );
    }

    #[test]
    fn group_without_owner_is_reassigned_by_the_allocation_at_once() {
        let mut m = mem_with_alloc();
        let rows = hour(
            &mut m,
            vec![
                json!({"kind": "fault", "fault": "group_untasked", "group": "AG1", "hour": H + 5}),
            ],
            None,
            &json!({}),
            H + 5,
        );
        let r = kinds(&rows, "recovery");
        assert_eq!(r.len(), 1);
        assert_eq!(
            (
                r[0]["class"].as_str(),
                r[0]["action"].as_str(),
                r[0]["by"].as_str()
            ),
            (Some("owner_lost"), Some("reassign"), Some("allocation"))
        );
        assert_eq!(r[0]["deadline"], json!(H + 5 + 2 * DAY));
        assert!(
            m.alloc.as_ref().unwrap().made_at <= H + 5 - DAY,
            "the allocation re-runs this hour"
        );
    }

    #[test]
    fn army_idle_at_war_is_detected_after_a_day_and_escalated_past_its_deadlines() {
        let mut m = mem_with_alloc();
        let plan = json!({"units": {"recovery": {"deadline_days": 1, "retries": 1}}});
        let armies = json!({"armies": [{"army": "Army 4", "divisions": ["d1", "d2"], "plan": []}, {"army": "Army 5", "divisions": ["d3"], "plan": [{"kind": "front"}]},
            {"army": "Army 6", "army_group": "AG1", "divisions": ["d4"]}], "army_groups": [{"army_group": "AG1", "plan": [{"kind": "front"}]}]});
        assert!(
            kinds(&hour(&mut m, vec![], Some(&armies), &plan, H), "fault").is_empty(),
            "not a day yet"
        );
        let rows = hour(&mut m, vec![], Some(&armies), &plan, H + DAY);
        let f = kinds(&rows, "fault");
        assert_eq!(
            f.len(),
            1,
            "only the army with no front of its own or of its group: {f:?}"
        );
        assert_eq!(f[0]["army"], "Army 4");
        assert_eq!(kinds(&rows, "recovery")[0]["action"], "watch_owner");
        let rows = hour(&mut m, vec![], Some(&armies), &plan, H + 2 * DAY);
        assert_eq!(kinds(&rows, "recovery")[0]["action"], "reassign");
        let rows = hour(&mut m, vec![], Some(&armies), &plan, H + 3 * DAY);
        assert!(
            rows.iter().any(|r| r["fault"] == "recovery_overdue"),
            "{rows:?}"
        );
        // the army takes a front: the fault closes a day later
        let busy = json!({"armies": [{"army": "Army 4", "divisions": ["d1"], "plan": [{"kind": "front"}]}]});
        hour(&mut m, vec![], Some(&busy), &plan, H + 3 * DAY + 1);
        let rows = hour(&mut m, vec![], Some(&busy), &plan, H + 4 * DAY + 1);
        assert_eq!(
            kinds(&rows, "recovery")[0]["outcome"],
            "closed_after_escalation"
        );
    }

    #[test]
    fn offensive_not_executing_goes_to_the_strategist_with_its_operation() {
        let mut m = mem_with_alloc();
        let plan = json!({"units": {"recovery": {"deadline_days": 1, "retries": 1}}});
        let f = |h| json!({"kind": "fault", "fault": "group_not_executing", "group": "AG1", "operation": "op_france", "hour": h, "form_failed": "group execute"});
        let r = hour(&mut m, vec![f(H)], None, &plan, H);
        assert_eq!(kinds(&r, "recovery")[0]["by"], "lines:execute");
        let r = hour(&mut m, vec![f(H + DAY)], None, &plan, H + DAY);
        assert_eq!(kinds(&r, "recovery")[0]["action"], "reassign");
        let r = hour(&mut m, vec![f(H + 2 * DAY)], None, &plan, H + 2 * DAY);
        let w = kinds(&r, "operation_waiting");
        assert_eq!(w.len(), 1);
        assert_eq!(
            (w[0]["operation"].as_str(), w[0]["chosen"].as_str()),
            (Some("op_france"), Some("recovery_escalated"))
        );
        assert_eq!(kinds(&r, "recovery")[0]["by"], "strategist");
        // escalated once: no more rows while it stands
        assert!(kinds(
            &hour(&mut m, vec![f(H + 3 * DAY)], None, &plan, H + 3 * DAY),
            "recovery"
        )
        .is_empty());
    }

    #[test]
    fn operation_stuck_in_prepare_past_its_wait_is_detected() {
        let mut m = mem_with_alloc();
        let mut op = Operation::new("op_france", vec!["FRA".into()], vec![], H - 40 * DAY);
        op.params.prepare_max_days = 30;
        m.ops.push(op);
        let rows = hour(&mut m, vec![], None, &json!({}), H);
        let f = kinds(&rows, "fault");
        assert_eq!(
            (f.len(), f[0]["fault"].as_str()),
            (1, Some("operation_prepare_overdue"))
        );
        let r = kinds(&rows, "recovery");
        assert_eq!(
            (r[0]["class"].as_str(), r[0]["action"].as_str()),
            (Some("operation_stuck"), Some("reassign"))
        );
        let rows = hour(&mut m, vec![], None, &json!({}), H + 2 * DAY);
        assert!(
            kinds(&rows, "operation_waiting")
                .iter()
                .any(|w| w["operation"] == "op_france"),
            "escalated at its deadline"
        );
    }

    #[test]
    fn border_below_its_hold_need_against_an_enemy_at_war() {
        let mut m = mem_with_alloc();
        m.ops
            .push(Operation::new("op_france", vec!["FRA".into()], vec![], H));
        let a = m.alloc.as_mut().unwrap();
        a.quota.insert("42:FRA".into(), (3, 0));
        a.quota.insert("50:SWI".into(), (2, 0));
        a.quota.insert("43:FRA".into(), (1, 0));
        a.task.insert("d1".into(), Task::Hold("42:FRA".into()));
        a.covered.insert("43:FRA".into(), 1);
        m.div_at.insert("d1".into(), (Some(42), None));
        let rows = hour(&mut m, vec![], None, &json!({}), H);
        let f = kinds(&rows, "fault");
        assert_eq!(
            f.len(),
            1,
            "only the French border short (a neutral is not an enemy at war): {f:?}"
        );
        assert_eq!(
            (f[0]["stretch"].as_str(), f[0]["standing"].as_u64()),
            (Some("42:FRA"), Some(1))
        );
        assert_eq!(kinds(&rows, "recovery")[0]["by"], "allocation:hold");
    }

    /// The recorded French border of 1940.05.13 (campaign 9de596bb: allocation D:67033 wants
    /// hold 21 on 42:FRA and 21 on 978:FRA, no front division covers either; the armies read
    /// RR:613 shows the holders' armies standing in states 51, 56, 57): the tasks were counted as
    /// holders and no fault came for ten days. Counted where they stand, both borders are short,
    /// the undelivered holds are named, and the remedy sends the order they wait for again.
    #[test]
    fn replay_0513_tasked_holders_elsewhere_are_not_a_held_border() {
        let mut m = mem_with_alloc();
        m.ops
            .push(Operation::new("op_france", vec!["FRA".into()], vec![], H));
        let a = m.alloc.as_mut().unwrap();
        a.quota.insert("42:FRA".into(), (21, 0));
        a.quota.insert("978:FRA".into(), (21, 0));
        a.covered.insert("42:BEL".into(), 11);
        for (i, (seg, at)) in std::iter::repeat_n(("42:FRA", 57), 21)
            .chain(std::iter::repeat_n(("978:FRA", 51), 19))
            .chain(std::iter::repeat_n(("978:FRA", 978), 2))
            .enumerate()
        {
            a.task.insert(format!("d{i}"), Task::Hold(seg.into()));
            m.div_at.insert(format!("d{i}"), (Some(at), None));
        }
        // one holder of 42 is on the march there: it counts
        m.div_at.insert("d0".into(), (Some(57), Some(42)));
        m.ledger.sent.insert(
            "army:Army 7|front".into(),
            crate::exec_units::control::Sent {
                hour: H - 5 * DAY,
                cause: "fallback:42:FRA:thin".into(),
                state: SentState::Applied,
                order_id: "u:1:aa".into(),
            },
        );
        let rows = hour(&mut m, vec![], None, &json!({}), H);
        let below: Vec<_> = kinds(&rows, "fault")
            .into_iter()
            .filter(|f| f["fault"] == "border_below_hold")
            .map(|f| {
                (
                    f["stretch"].as_str().unwrap().to_string(),
                    f["standing"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            below,
            vec![("42:FRA".to_string(), 1), ("978:FRA".to_string(), 2)],
            "counted where they stand, both French stretches are short"
        );
        let absent: Vec<_> = kinds(&rows, "fault")
            .into_iter()
            .filter(|f| f["fault"] == "hold_not_delivered")
            .collect();
        assert_eq!(absent.len(), 2);
        assert_eq!(absent[0]["tasked_absent"], 20);
        assert_eq!(
            absent[0]["order"]["key"], "army:Army 7|front",
            "the fault names the order the holders wait for"
        );
        let rec = kinds(&rows, "recovery");
        assert!(
            rec.iter().any(|r| r["by"] == "allocation:hold"
                && r["reason"].as_str().unwrap().contains("sent again")),
            "{rec:?}"
        );
        assert!(
            !m.ledger.sent.contains_key("army:Army 7|front"),
            "the order the holders waited for goes again"
        );
    }

    #[test]
    fn refused_order_keeps_its_cause_and_its_producer_decides_it_again() {
        let mut m = mem_with_alloc();
        m.ledger.sent.insert(
            "army:Army 5|assign".into(),
            Sent {
                hour: H,
                cause: "hold:74".into(),
                state: SentState::Refused("blocked_beside_group_plan".into()),
                order_id: "u:1".into(),
            },
        );
        let row = json!({"kind": "fault", "fault": "blocked_beside_group_plan", "army": "Army 5", "group": "AG1", "rule": "hold:74", "hour": H,
            "order": {"id": "u:1", "tool": "hoi4_army_assign"}, "reason": "Army 5 is in AG1, whose plan stands"});
        let mut rows = vec![row];
        run(&mut m, None, &json!({}), H, true, &mut rows);
        let r = kinds(&rows, "recovery");
        assert_eq!(r[0]["cause"], "Army 5 is in AG1, whose plan stands");
        assert_eq!(m.ledger.sent.len(), 1, "watched until the deadline");
        let mut rows = vec![
            json!({"kind": "fault", "fault": "blocked_beside_group_plan", "group": "AG1", "hour": H + 2 * DAY, "order": {"id": "u:1"}}),
        ];
        run(&mut m, None, &json!({}), H + 2 * DAY, true, &mut rows);
        assert_eq!(kinds(&rows, "recovery")[0]["action"], "retry");
        assert!(
            m.ledger.sent.is_empty(),
            "the refused entry is forgotten: the producer proposes again"
        );
    }

    #[test]
    fn the_same_refusal_again_and_again_is_one_fault() {
        let mut m = mem_with_alloc();
        for i in 0..3 {
            m.ledger.sent.insert(
                format!("army:A{i}|front"),
                Sent {
                    hour: H,
                    cause: "x".into(),
                    state: SentState::Refused("invalid_target".into()),
                    order_id: format!("u:{i}"),
                },
            );
        }
        let rows = hour(&mut m, vec![], None, &json!({}), H);
        let f = kinds(&rows, "fault");
        assert_eq!(
            (f.len(), f[0]["fault"].as_str(), f[0]["rule"].as_str()),
            (
                1,
                Some("refused_repeatedly"),
                Some("kind:front|invalid_target")
            )
        );
        hour(&mut m, vec![], None, &json!({}), H + DAY);
        hour(&mut m, vec![], None, &json!({}), H + 2 * DAY);
        assert!(
            m.ledger.sent.is_empty(),
            "all three forgotten at the deadline"
        );
    }

    /// chain36 (fd9d9670): 486 refused_repeatedly faults, 423 of them the core's own same-cause
    /// hold (an order still pending, proposed again a day later) and 63 posts that never ran,
    /// counted for the whole run: none of those is an answer about the order. The game's own
    /// refusals count inside the window and leave it after: the fault ends when they stop.
    #[test]
    fn only_the_games_recent_refusals_make_a_repeated_refusal() {
        let mut m = mem_with_alloc();
        for i in 0..12 {
            let code = if i % 2 == 0 {
                "unchanged_cause"
            } else {
                "never_ran"
            };
            m.ledger.sent.insert(
                format!("division:d{i}|unassigned"),
                Sent {
                    hour: H - i * DAY,
                    cause: "unassigned:66".into(),
                    state: SentState::Refused(code.into()),
                    order_id: format!("u:{i}"),
                },
            );
        }
        let rows = hour(&mut m, vec![], None, &json!({}), H);
        assert!(
            !kinds(&rows, "fault")
                .iter()
                .any(|f| f["fault"] == "refused_repeatedly"),
            "the core's holds are no refusal"
        );
        // three game refusals over the last days: a fault
        let mut m = mem_with_alloc();
        for i in 0..3 {
            m.ledger.sent.insert(
                format!("army:A{i}|group"),
                Sent {
                    hour: H - i * DAY,
                    cause: "g".into(),
                    state: SentState::Refused("invalid_target".into()),
                    order_id: format!("g:{i}"),
                },
            );
        }
        let rows = hour(&mut m, vec![], None, &json!({}), H);
        assert!(kinds(&rows, "fault")
            .iter()
            .any(|f| f["rule"] == "kind:group|invalid_target"));
        // no new refusal for longer than the window: the count leaves it and the fault ends
        let p = RecoverParams::from_plan(&json!({}));
        let later = H + (p.retries as i64 + 2) * p.deadline_days * DAY;
        let mut r2 = Recovery {
            refusal_hours: [(
                "group|invalid_target".to_string(),
                vec![H, H - DAY, H - 2 * DAY],
            )]
            .into(),
            ..Default::default()
        };
        let rows = r2.detect(&mem_with_alloc(), None, &p, later, false);
        assert!(
            !rows.iter().any(|f| f["fault"] == "refused_repeatedly"),
            "{rows:?}"
        );
        assert!(r2.refusals.is_empty());
    }

    #[test]
    fn a_stall_waits_its_operations_stall_days_then_takes_the_next_objective() {
        let mut m = mem_with_alloc();
        let mut op = Operation::new("op_poland", vec!["POL".into()], vec![], H);
        op.params.breakthrough_max_days = 5;
        m.ops.push(op);
        m.ledger.group_objective.insert("AG1".into(), 77);
        // the battle lines' force read says more force cannot reach the objective
        m.ledger.gate.insert("stall_force:AG1".into(), (H, 1, 0));
        let f = |h| json!({"kind": "fault", "fault": "attack_stalled", "group": "AG1", "operation": "op_poland", "hour": h});
        let r = hour(&mut m, vec![f(H)], None, &json!({}), H);
        assert_eq!(kinds(&r, "recovery")[0]["deadline"], json!(H + 5 * DAY));
        for d in 1..5 {
            assert!(kinds(
                &hour(&mut m, vec![f(H + d * DAY)], None, &json!({}), H + d * DAY),
                "recovery"
            )
            .is_empty());
        }
        let r = hour(&mut m, vec![f(H + 5 * DAY)], None, &json!({}), H + 5 * DAY);
        assert_eq!(kinds(&r, "recovery")[0]["action"], "redraw");
        assert!(m.ledger.objective_out["AG1"].contains_key(&77));
        assert!(!m.ledger.group_objective.contains_key("AG1"));
    }

    /// A stall whose force read sent divisions (or was never taken) keeps its objective at the
    /// deadline: force before any redraw; only a read saying force cannot reach it lets it go.
    #[test]
    fn a_stall_with_force_still_to_send_keeps_its_objective() {
        for gate in [Some((H, 0u32, 6usize)), None] {
            let mut m = mem_with_alloc();
            let mut op = Operation::new("op_poland", vec!["POL".into()], vec![], H);
            op.params.breakthrough_max_days = 5;
            m.ops.push(op);
            m.ledger.group_objective.insert("AG1".into(), 77);
            if let Some(gt) = gate {
                m.ledger.gate.insert("stall_force:AG1".into(), gt);
            }
            let f = |h| json!({"kind": "fault", "fault": "attack_stalled", "group": "AG1", "operation": "op_poland", "hour": h});
            for d in 0..=5 {
                hour(&mut m, vec![f(H + d * DAY)], None, &json!({}), H + d * DAY);
            }
            assert_eq!(
                m.ledger.group_objective.get("AG1"),
                Some(&77),
                "{gate:?}: the objective stands while force can go"
            );
            assert!(
                m.ledger
                    .objective_out
                    .get("AG1")
                    .is_none_or(|o| !o.contains_key(&77)),
                "{gate:?}"
            );
        }
    }

    /// The units faults of a recorded campaign (CAMP39: Poland and the West), replayed hour by
    /// hour: every fault opens a recovery row, every open fault ends closed, acted on or escalated.
    #[test]
    fn replay_camp39_faults_each_followed_by_a_recovery_row() {
        let rows: Vec<Value> = include_str!("fixtures/camp39_unit_faults.jsonl")
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        assert!(rows.len() > 300);
        let mut m = mem_with_alloc();
        let mut by_hour: BTreeMap<GameHour, Vec<Value>> = BTreeMap::new();
        for r in rows {
            by_hour
                .entry(r["hour"].as_i64().unwrap())
                .or_default()
                .push(r);
        }
        let last = *by_hour.keys().last().unwrap();
        let (mut faults, mut opened, mut overdue) = (BTreeSet::new(), BTreeSet::new(), 0);
        for (h, rows) in by_hour {
            for r in &rows {
                faults.insert((class_of(r).unwrap().name().to_string(), object_of(r)));
            }
            let out = hour(&mut m, rows, None, &json!({}), h);
            for r in kinds(&out, "recovery")
                .into_iter()
                .filter(|r| r["outcome"] == "opened")
            {
                opened.insert((
                    r["class"].as_str().unwrap().to_string(),
                    r["object"].as_str().unwrap().to_string(),
                ));
            }
            overdue += out
                .iter()
                .filter(|r| r["fault"] == "recovery_overdue")
                .count();
        }
        assert_eq!(
            faults, opened,
            "every fault of the record has its recovery row"
        );
        assert!(
            overdue > 0,
            "the record's standing faults (op_france not executing) end escalated, loudly"
        );
        let out = hour(&mut m, vec![], None, &json!({}), last + 2 * DAY);
        assert!(
            m.recovery.open.is_empty() && !kinds(&out, "recovery").is_empty(),
            "every fault ends closed"
        );
    }
}
