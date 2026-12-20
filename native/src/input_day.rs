//! THE INPUT'S DAY ROW: per game day, what the shared input carried and who waited for it.
//!
//! The core's outbox reports every posted order (its lane and the game hours it waited since its
//! decision) and every order cut because it waited past its own validity (its kind's tolerance);
//! the controller queue reports the wall it was held and its longest wait per tool; the units lane
//! reports the division orders it did not emit because they would change nothing. At the first
//! hour of a new game day the row of the day before is written:
//! `{"kind":"input_day", "day", "input_busy_share", "orders_by_lane", "orders_dropped_unchanged",
//! "max_wait_h_by_lane", "controller_wait_h_by_tool", "faults"}`. A fault names every lane whose
//! order waited longer than its own validity (`input_wait_past_validity`).
use std::collections::BTreeMap;
use std::sync::Mutex;

use serde_json::{json, Value};

pub type GameHour = i64;

type ControllerMaps = (BTreeMap<String, u64>, BTreeMap<String, u64>);

/// Longest controller wait per tool [ms], and orders the controller answered `input_busy` (their
/// deadline passed in the queue) per tool, since the day row last took them.
static CONTROLLER: Mutex<Option<ControllerMaps>> = Mutex::new(None);

/// The controller queue's note of one wait: `expired` when the order's deadline passed waiting.
pub fn note_controller_wait(tool: &str, waited_ms: u64, expired: bool) {
    let mut g = CONTROLLER.lock().unwrap_or_else(|p| p.into_inner());
    let (max, exp) = g.get_or_insert_with(Default::default);
    let m = max.entry(tool.to_string()).or_default();
    *m = (*m).max(waited_ms);
    if expired {
        *exp.entry(tool.to_string()).or_default() += 1;
    }
}

fn take_controller() -> (BTreeMap<String, u64>, BTreeMap<String, u64>) {
    CONTROLLER
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
        .unwrap_or_default()
}

/// The day being counted.
#[derive(Clone, Debug, Default)]
pub struct InputDay {
    day: Option<GameHour>,
    posted: BTreeMap<&'static str, u64>,
    max_wait: BTreeMap<&'static str, GameHour>,
    /// lane -> (orders past their validity, the longest wait, that order's validity, its tool)
    past: BTreeMap<&'static str, (u64, GameHour, GameHour, String)>,
    /// the counters' readings at the day's start: (controller held ms, dropped unchanged, wall ms)
    start: Option<(u64, u64, u128)>,
}

impl InputDay {
    /// An order posted after waiting `waited` game hours in the outbox.
    pub fn posted(&mut self, lane: &'static str, waited: GameHour) {
        *self.posted.entry(lane).or_default() += 1;
        let m = self.max_wait.entry(lane).or_default();
        *m = (*m).max(waited);
    }

    /// An order cut unposted: it waited `waited` game hours, past its kind's `validity`.
    pub fn past_validity(
        &mut self,
        lane: &'static str,
        tool: &str,
        waited: GameHour,
        validity: GameHour,
    ) {
        let m = self.max_wait.entry(lane).or_default();
        *m = (*m).max(waited);
        let e = self
            .past
            .entry(lane)
            .or_insert((0, 0, validity, tool.to_string()));
        e.0 += 1;
        if waited > e.1 {
            e.1 = waited;
            e.2 = validity;
            e.3 = tool.to_string();
        }
    }

    /// The hour's turn: at a new game day, the row of the day before (None otherwise, and on the
    /// first hour seen). `held_ms` and `dropped` are the running totals of the controller's held
    /// wall and the lanes' unemitted orders; `wall_ms` the wall clock; `hour_ms` the measured
    /// wall of one game hour (the controller's waits in game hours), when known.
    pub fn roll(
        &mut self,
        hour: GameHour,
        held_ms: u64,
        dropped: u64,
        wall_ms: u128,
        hour_ms: Option<f64>,
    ) -> Option<Value> {
        let day = hour.div_euclid(24);
        if self.day == Some(day) {
            return None;
        }
        let prev = self.day.replace(day);
        let start = self.start.replace((held_ms, dropped, wall_ms));
        let (cw, cexp) = take_controller();
        let (prev, (h0, d0, w0)) = match (prev, start) {
            (Some(p), Some(s)) => (p, s),
            _ => {
                self.reset();
                return None;
            }
        };
        let wall = wall_ms.saturating_sub(w0) as f64;
        let share = if wall > 0.0 {
            (held_ms.saturating_sub(h0) as f64 / wall).min(1.0)
        } else {
            0.0
        };
        let mut faults: Vec<Value> = self
            .past
            .iter()
            .map(|(lane, (n, w, v, tool))| {
                json!({"fault": "input_wait_past_validity", "lane": lane, "orders": n,
                "max_wait_h": w, "validity_h": v, "tool": tool})
            })
            .collect();
        for (tool, n) in &cexp {
            faults.push(json!({"fault": "input_wait_past_validity", "lane": "controller", "tool": tool, "orders": n}));
        }
        let to_h = |ms: u64| {
            hour_ms
                .filter(|h| *h > 0.0)
                .map(|h| ((ms as f64 / h) * 10.0).round() / 10.0)
        };
        let cwait: BTreeMap<&String, Value> = cw
            .iter()
            .map(|(t, ms)| (t, json!({"ms": ms, "hours": to_h(*ms)})))
            .collect();
        let row = json!({
            "kind": "input_day", "day": prev, "hour": hour,
            "input_busy_share": (share * 1000.0).round() / 1000.0,
            "orders_by_lane": self.posted, "orders": self.posted.values().sum::<u64>(),
            "orders_dropped_unchanged": dropped.saturating_sub(d0),
            "max_wait_h_by_lane": self.max_wait,
            "controller_wait_by_tool": cwait,
            "faults": faults,
        });
        self.reset();
        Some(row)
    }

    fn reset(&mut self) {
        self.posted.clear();
        self.max_wait.clear();
        self.past.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_row_counts_lanes_waits_busy_share_and_names_a_wait_past_validity() {
        let mut d = InputDay::default();
        assert!(
            d.roll(24, 0, 0, 0, Some(100.0)).is_none(),
            "the first hour seen opens the day"
        );
        d.posted("units", 1);
        d.posted("units", 0);
        d.posted("air", 5);
        d.past_validity("air", "hoi4_air_mission", 30, 24);
        assert!(d.roll(30, 500, 3, 1000, Some(100.0)).is_none(), "same day");
        let row = d
            .roll(48, 1200, 10, 2400, Some(100.0))
            .expect("a new day writes the row");
        assert_eq!(row["day"], 1);
        assert_eq!(row["orders_by_lane"]["units"], 2);
        assert_eq!(row["orders"], 3);
        assert_eq!(row["orders_dropped_unchanged"], 10);
        assert_eq!(row["max_wait_h_by_lane"]["air"], 30);
        assert_eq!(row["input_busy_share"], 0.5);
        let f = &row["faults"][0];
        assert_eq!(f["fault"], "input_wait_past_validity");
        assert_eq!(f["lane"], "air");
        assert_eq!(f["validity_h"], 24);
        // the next day starts empty
        let row = d.roll(72, 1200, 10, 3400, Some(100.0)).unwrap();
        assert_eq!(row["orders"], 0);
        assert_eq!(row["input_busy_share"], 0.0);
        // (the controller's notes are process-wide: other tests may add theirs)
        assert!(row["faults"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["lane"] == "controller"));
    }
}
