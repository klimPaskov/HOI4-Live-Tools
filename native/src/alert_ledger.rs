//! THE ALERT LEDGER: every alert the game itself shows the player (`hoi4_alerts`, the top bar's
//! icons) is a piece of work with an owner. The owner is the lane the alert's route names
//! (`plan_manage::alert_owner`, keyed by the alert's own identity; the lane's run name and the
//! order tools the alert's own text names count as the same owner). The ledger keeps, per open
//! alert: since when it stands, when its owner was last woken for it, and the owner's last
//! answer. An answer is an action (a decision row of the owner's that chose or sent something)
//! or a hold (a row or note that names why not, and the hour it is looked at again: the row's
//! `recheck_hour`, else a game day on). The ledger then:
//! - wakes the owner again on the answer's re-check hour (a held alert is re-checked on its date);
//! - writes a fault row and escalates (ends the owner's timers and raises it with the reason) when
//!   an alert stands a game day past the owner's wake with neither an action nor a hold;
//! - writes a fault row a game day for an alert no lane owns, naming why (no route, or a read
//!   that cannot name it);
//! - writes one `alert_day` row a game day: every alert standing, its days, owner and last answer.
//!
//! Pure and read-free: it works on the alerts the core's picture already holds and on the
//! decision rows the lanes write anyway (`tap`), so it never delays an order.
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;

type GameHour = i64;
const DAY: GameHour = 24;

/// Who owns an alert, from its identity.
#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    /// the lane names that answer it (the route's step and the lane it runs under)
    Lane(Vec<String>),
    /// information, no work (`at_war`)
    Info,
    /// no lane owns it: why
    Unowned(String),
}

/// An owner's answer to an alert.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub hour: GameHour,
    /// an action (true) or a hold with its reason (false)
    pub act: bool,
    pub by: String,
    pub why: String,
    /// the hour the owner looks at the alert again
    pub recheck: GameHour,
}

#[derive(Clone, Debug)]
struct Entry {
    since: GameHour,
    owner: Owner,
    /// order tools the alert's own text names (`hoi4_...`)
    tools: Vec<String>,
    /// the last hour the owner was woken for it (its appearance, then each re-check)
    woke: GameHour,
    answer: Option<Answer>,
    faulted: Option<GameHour>,
}

/// What a turn of the ledger asks of the cadence.
#[derive(Default, Debug)]
pub struct Turn {
    /// (lane, why): re-checks due at the lane's normal priority
    pub wake: Vec<(String, String)>,
    /// (lane, why): unanswered past the wake's day: woken ahead of routine work, timers ended
    pub escalate: Vec<(String, String)>,
    /// fault and daily rows for the decision record
    pub rows: Vec<Value>,
}

#[derive(Default, Debug)]
pub struct Ledger {
    entries: BTreeMap<String, Entry>,
    day: Option<GameHour>,
}

/// The `hoi4_...` tool names in an alert's own text.
pub fn tools_named(todo: &str) -> Vec<String> {
    todo.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| w.starts_with("hoi4_"))
        .map(str::to_string)
        .collect()
}

fn lane_of(by: &str) -> &str {
    by.rsplit(':').next().unwrap_or(by)
}

impl Ledger {
    /// The hour's open alerts: (name, owner, the alert's own text). Returns the wakes, the
    /// escalations and the rows of this hour.
    pub fn see(&mut self, hour: GameHour, open: &[(String, Owner, String)]) -> Turn {
        let mut t = Turn::default();
        self.entries
            .retain(|name, _| open.iter().any(|(n, _, _)| n == name));
        for (name, owner, todo) in open {
            let e = self.entries.entry(name.clone()).or_insert_with(|| Entry {
                since: hour,
                owner: owner.clone(),
                tools: tools_named(todo),
                woke: hour,
                answer: None,
                faulted: None,
            });
            e.owner = owner.clone();
            let fault_due = e.faulted.is_none_or(|f| hour - f >= DAY);
            match &e.owner {
                Owner::Info => {}
                Owner::Unowned(why) => {
                    if fault_due {
                        e.faulted = Some(hour);
                        t.rows.push(json!({"v": 1, "hour": hour, "kind": "fault", "by": "core:alerts",
                            "chose": {"id": name}, "standing_h": hour - e.since,
                            "why": format!("no lane owns the game's {name} alert ({why}); it has stood {} game hours", hour - e.since)}));
                    }
                }
                Owner::Lane(lanes) => {
                    let lane = lanes.last().cloned().unwrap_or_default();
                    match e.answer.as_ref().filter(|a| a.hour >= e.woke) {
                        Some(a) if hour >= a.recheck => {
                            e.woke = hour;
                            t.wake.push((
                                lane,
                                format!(
                                    "alert {name}: re-check due ({}: {})",
                                    if a.act { "acted" } else { "held" },
                                    a.why
                                ),
                            ));
                        }
                        Some(_) => {}
                        None if hour - e.woke >= DAY && fault_due => {
                            e.faulted = Some(hour);
                            let why = format!("the game's {name} alert has stood {} game hours, {} since its owner {lane} was woken, with neither an action nor a hold that names its reason and re-check date", hour - e.since, hour - e.woke);
                            t.rows.push(json!({"v": 1, "hour": hour, "kind": "fault", "by": "core:alerts",
                                "chose": {"id": name, "owner": lane}, "standing_h": hour - e.since, "why": why}));
                            t.escalate.push((
                                lane,
                                format!("escalated: alert {name} unanswered {} h", hour - e.woke),
                            ));
                        }
                        None => {}
                    }
                }
            }
        }
        let today = hour.div_euclid(DAY);
        if self.day.replace(today).is_some_and(|d| d != today) && !self.entries.is_empty() {
            t.rows.push(self.day_row(hour));
        }
        t
    }

    /// One row: every alert standing, its days, owner and last answer.
    pub fn day_row(&self, hour: GameHour) -> Value {
        let alerts: Vec<Value> = self
            .entries
            .iter()
            .map(|(name, e)| {
                let owner = match &e.owner {
                    Owner::Lane(l) => json!(l.last()),
                    Owner::Info => json!("info"),
                    Owner::Unowned(why) => json!(format!("none: {why}")),
                };
                json!({"alert": name, "since_hour": e.since, "days": (hour - e.since) as f64 / DAY as f64,
                    "owner": owner,
                    "last_answer": e.answer.as_ref().map(|a| json!({"kind": if a.act { "act" } else { "hold" },
                        "by": a.by, "hour": a.hour, "why": a.why, "recheck_hour": a.recheck})),
                    "faulted_hour": e.faulted})
            })
            .collect();
        json!({"v": 1, "hour": hour, "kind": "alert_day", "by": "core:alerts", "alerts": alerts,
            "why": format!("{} alerts stand", alerts.len())})
    }

    /// A decision row of any lane: an answer to the alerts its writer owns.
    pub fn answer(&mut self, row: &Value) {
        let kind = row["kind"].as_str().unwrap_or("");
        let hours = &row["hours"];
        let h = |k: &str| hours[k].as_i64().unwrap_or(0);
        let act = match kind {
            "choose" | "verdict" | "spent" => true,
            "hold" | "decline" => false,
            "pool_day" if h("acted") > 0 => true,
            "pool_day" if h("declined") + h("not_idle") > 0 => false,
            _ => return,
        };
        let Some(hour) = row["hour"].as_i64() else {
            return;
        };
        let by = row["by"].as_str().unwrap_or("");
        let id = row["chose"]["id"].as_str().unwrap_or("");
        let order = row["chose"]["order"].as_str().unwrap_or("");
        let recheck = row["recheck_hour"]
            .as_i64()
            .filter(|r| *r > hour)
            .unwrap_or(hour + DAY);
        let why = row["why"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(200)
            .collect::<String>();
        for (name, e) in self.entries.iter_mut() {
            let Owner::Lane(lanes) = &e.owner else {
                continue;
            };
            let owns = lanes.iter().any(|l| l == lane_of(by))
                || id == name
                || (!order.is_empty() && e.tools.iter().any(|t| t == order));
            if owns && hour >= e.since {
                e.answer = Some(Answer {
                    hour,
                    act,
                    by: by.to_string(),
                    why: why.clone(),
                    recheck,
                });
            }
        }
    }

    /// A lane's written status note (the manage rules write notes, not rows): a hold of the
    /// alert it concerns, re-checked a game day on.
    pub fn note(&mut self, alert: &str, by: &str, hour: GameHour, why: &str) {
        if let Some(e) = self.entries.get_mut(alert) {
            let newer = e.answer.as_ref().is_none_or(|a| hour > a.hour);
            if newer && hour >= e.since {
                e.answer = Some(Answer {
                    hour,
                    act: false,
                    by: by.to_string(),
                    why: why.chars().take(200).collect(),
                    recheck: hour + DAY,
                });
            }
        }
    }

    /// The owner lanes of the alerts standing (for the notes' lookup).
    pub fn owned(&self) -> Vec<(String, String, GameHour)> {
        self.entries
            .iter()
            .filter_map(|(n, e)| match &e.owner {
                Owner::Lane(l) => {
                    Some((n.clone(), l.first().cloned().unwrap_or_default(), e.since))
                }
                _ => None,
            })
            .collect()
    }
}

thread_local! {
    /// The decision rows written since the ledger last drained them (the core and the cadence
    /// run on one thread; a test thread keeps its own).
    static TAP: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
}

/// The most rows kept between two drains (a run whose ledger never drains keeps the newest).
const TAP_KEEP: usize = 4096;

/// Every decision row the lanes write passes here (`owners::append_records`, the core's writer).
pub fn tap(records: &[Value]) {
    TAP.with(|t| {
        let mut t = t.borrow_mut();
        for r in records {
            if matches!(
                r["kind"].as_str(),
                Some("choose" | "verdict" | "spent" | "hold" | "decline" | "pool_day")
            ) {
                t.push(
                    json!({"kind": r["kind"], "by": r["by"], "hour": r["hour"], "why": r["why"],
                    "chose": {"id": r["chose"]["id"], "order": r["chose"]["order"]},
                    "hours": r["hours"], "recheck_hour": r["recheck_hour"]}),
                );
            }
        }
        let n = t.len();
        if n > TAP_KEEP {
            t.drain(..n - TAP_KEEP);
        }
    });
}

/// The rows tapped since the last drain.
pub fn drain() -> Vec<Value> {
    TAP.with(|t| std::mem::take(&mut *t.borrow_mut()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(l: &str) -> Owner {
        Owner::Lane(vec![l.to_string()])
    }
    fn open(v: &[(&str, Owner)]) -> Vec<(String, Owner, String)> {
        v.iter()
            .map(|(n, o)| (n.to_string(), o.clone(), String::new()))
            .collect()
    }

    #[test]
    fn a_new_alert_unanswered_a_day_is_a_fault_that_escalates_its_owner() {
        let mut l = Ledger::default();
        let o = open(&[("mio_traits", lane("mio"))]);
        assert!(
            l.see(100, &o).rows.is_empty(),
            "the appearance itself is no fault"
        );
        assert!(l.see(110, &o).escalate.is_empty(), "the owner has its day");
        let t = l.see(124, &o);
        assert_eq!(t.escalate.len(), 1, "{t:?}");
        assert_eq!(t.escalate[0].0, "mio");
        let f = t
            .rows
            .iter()
            .find(|r| r["kind"] == "fault")
            .expect("fault row");
        assert_eq!(f["chose"]["id"], "mio_traits");
        assert!(
            l.see(130, &o).rows.iter().all(|r| r["kind"] != "fault"),
            "one fault a game day"
        );
        assert!(
            l.see(148, &o).rows.iter().any(|r| r["kind"] == "fault"),
            "repeated the next day"
        );
    }

    #[test]
    fn a_held_alert_is_rechecked_on_its_date_and_not_faulted_before() {
        let mut l = Ledger::default();
        let o = open(&[("decisions_available", lane("decisions"))]);
        l.see(100, &o);
        l.answer(&json!({"kind": "hold", "by": "pool:decisions", "hour": 105, "why": "no decision pays its cost", "recheck_hour": 200}));
        for h in [124, 150, 199] {
            let t = l.see(h, &o);
            assert!(
                t.rows.iter().all(|r| r["kind"] != "fault")
                    && t.wake.is_empty()
                    && t.escalate.is_empty(),
                "{h}: {t:?}"
            );
        }
        let t = l.see(200, &o);
        assert_eq!(t.wake.len(), 1, "woken on its re-check date: {t:?}");
        assert!(t.wake[0].1.contains("no decision pays its cost"));
        // not answered after the re-check wake: a fault a game day later
        assert!(l.see(223, &o).escalate.is_empty());
        assert_eq!(l.see(224, &o).escalate.len(), 1);
    }

    #[test]
    fn an_action_by_the_tool_the_alert_names_answers_it() {
        let mut l = Ledger::default();
        let o = vec![(
            "air_wings_without_mission".to_string(),
            lane("air"),
            "air wings have no mission: hoi4_air_mission".to_string(),
        )];
        l.see(0, &o);
        l.answer(&json!({"kind": "choose", "by": "lane:other", "hour": 3, "chose": {"id": "x", "order": "hoi4_air_mission"}}));
        assert!(
            l.see(30, &o).escalate.is_empty(),
            "the order of the named tool answered it"
        );
    }

    #[test]
    fn an_unowned_alert_is_a_fault_naming_why_and_info_is_not() {
        let mut l = Ledger::default();
        let o = open(&[
            (
                "frame_20",
                Owner::Unowned("the read names frame 20 only".into()),
            ),
            ("at_war", Owner::Info),
        ]);
        let t = l.see(5, &o);
        let f: Vec<&Value> = t.rows.iter().filter(|r| r["kind"] == "fault").collect();
        assert_eq!(f.len(), 1, "{t:?}");
        assert!(f[0]["why"].as_str().unwrap().contains("frame 20"));
        assert!(t.escalate.is_empty() && t.wake.is_empty());
    }

    #[test]
    fn a_pool_day_of_idle_hours_is_no_answer_and_declined_hours_are() {
        let mut l = Ledger::default();
        let o = open(&[("modify_officer_corps", lane("officer_corps"))]);
        l.see(0, &o);
        l.answer(&json!({"kind": "pool_day", "by": "pool:officer_corps", "hour": 2, "chose": {"id": "modify_officer_corps"}, "hours": {"nothing": 2, "declined": 0, "acted": 0, "not_idle": 0}}));
        assert_eq!(l.see(24, &o).escalate.len(), 1, "idle hours answer nothing");
        l.answer(&json!({"kind": "pool_day", "by": "pool:officer_corps", "hour": 30, "chose": {"id": "modify_officer_corps"}, "hours": {"nothing": 0, "declined": 22, "acted": 0, "not_idle": 0}}));
        assert!(l.see(40, &o).escalate.is_empty());
    }

    #[test]
    fn the_day_row_lists_every_standing_alert_with_owner_days_and_last_answer() {
        let mut l = Ledger::default();
        let o = open(&[("resistance", lane("occupation")), ("at_war", Owner::Info)]);
        l.see(0, &o);
        l.note(
            "resistance",
            "occupation",
            5,
            "law kept: resistance below the ladder's step",
        );
        let t = l.see(48, &o);
        let row = t
            .rows
            .iter()
            .find(|r| r["kind"] == "alert_day")
            .expect("day row");
        let a = row["alerts"].as_array().unwrap();
        assert_eq!(a.len(), 2);
        let r = a.iter().find(|x| x["alert"] == "resistance").unwrap();
        assert_eq!(r["owner"], "occupation");
        assert_eq!(r["days"], 2.0);
        assert_eq!(r["last_answer"]["kind"], "hold");
        // a cleared alert leaves the ledger
        l.see(50, &open(&[("at_war", Owner::Info)]));
        assert_eq!(l.day_row(50)["alerts"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn the_tap_keeps_answers_only_and_the_ledger_sends_nothing() {
        drain();
        tap(&[
            json!({"kind": "fault", "by": "pool:x", "hour": 1}),
            json!({"kind": "hold", "by": "pool:x", "hour": 1, "why": "w"}),
        ]);
        let rows = drain();
        assert_eq!(rows.len(), 1);
        // the ledger's turn carries rows and wakes only: no order exists in its output
        let mut l = Ledger::default();
        let t = l.see(0, &open(&[("x", lane("x"))]));
        assert!(t.rows.iter().all(|r| r["chose"]["order"].is_null()));
    }
}
