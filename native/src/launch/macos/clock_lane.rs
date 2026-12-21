//! The second Control: a clock write the in-process module serves (no key, no window, no cursor) runs here,
//! beside the shared input controller, never behind it. An input tool holds `Control` for its whole UI run
//! (seconds); a module clock write needs none of what that lock guards (the keys, the window, the cursor), only:
//! - the clock journal (its own short lock, shared with the keys route, which takes it inside `Control`);
//! - the lease and the campaign identity, read from a copy `Control` publishes each time it is let go
//!   (`Mirror`): the lease and the epoch can change only inside `Control`, so the copy is the last word on them;
//! - a fresh read of the game's clock context checked against that copy. Nothing persisted is written here
//!   (the controller-epoch file has one writer, `Control`'s guard: its store holds an exclusive lock, so a second
//!   guard cannot even bind, see `two_writers_of_the_epoch_file_quarantine_each_other`).
//!
//! Anything the lane cannot decide alone (no module, the module refusing before the game, a test session that
//! follows loads, a quarantined guard, a lease the copy does not show) goes the old way, through `Control`.
use super::{
    clock_answer, clock_pause_target, clock_request, module_clock_channel, ClockIo, ClockWriter,
    Guard,
};
use crate::{
    actions::{Action, Epoch, Journal, State},
    error::{Error, Result},
    game,
    input_lease::LeaseView,
    platform::Process,
};
use serde_json::{json, Value};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

/// What the lane needs of `Control`, copied when `Control` is let go.
#[derive(Clone, Debug)]
pub(super) struct Mirror {
    pub epoch: Epoch,
    pub anchors: [u64; 3],
    pub playthrough: String,
    pub latest_date: i32,
    /// the guard quarantined, or a test session (its guard follows loads and country switches): the lane stands aside
    pub stand_aside: bool,
    pub lease: LeaseView,
}

impl Mirror {
    pub(super) fn of(guard: &Guard, lease: LeaseView) -> Self {
        Self {
            epoch: guard.epoch.clone(),
            anchors: guard.anchors,
            playthrough: guard.playthrough.clone(),
            latest_date: guard.latest_date,
            stand_aside: guard.poisoned
                || guard.persisted.blocked()
                || guard.testing
                || guard.follow.is_some(),
            lease,
        }
    }
    /// The clock context checked against the copy (pure): the same game, campaign and player, no earlier date.
    pub(super) fn check(
        &self,
        identity: Option<&crate::platform::Identity>,
        c: &game::ClockContext,
    ) -> Result<State> {
        if identity != Some(&self.epoch.game) {
            return Err(Error::new("ownership_changed", "Clock process differs"));
        }
        if c.anchors != self.anchors
            || c.playthrough_id != self.playthrough
            || c.player != self.epoch.player
            || c.date_raw < self.latest_date
        {
            return Err(Error::new(
                "ownership_changed",
                "Campaign context changed; a fresh owned run is required",
            ));
        }
        Ok(State {
            epoch: self.epoch.clone(),
            paused: c.paused,
            speed: c.speed,
        })
    }
}

/// The lane's shared parts: the copy and the clock journal (the same journal `Control` holds).
#[derive(Clone)]
pub(super) struct Lane {
    pub mirror: Arc<Mutex<Option<Mirror>>>,
    pub journal: Arc<Mutex<Journal>>,
}

/// Counts of the lane, for the run's rows.
static SERVED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static ASIDE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(super) fn stats() -> Value {
    use std::sync::atomic::Ordering::Relaxed;
    json!({"served": SERVED.load(Relaxed), "stood_aside": ASIDE.load(Relaxed)})
}

struct LaneIo<'a> {
    process: &'a dyn Process,
    mirror: &'a Mirror,
    token: &'a str,
}

impl ClockIo for LaneIo<'_> {
    fn observe(&mut self) -> Result<State> {
        let mut retries = 0;
        let c = loop {
            match game::clock_context(self.process) {
                Err(e) if e.code == "torn_read" && retries < 3 => {
                    retries += 1;
                    crate::phase::sleep(Duration::from_millis(2));
                }
                r => break r?,
            }
        };
        self.mirror.check(self.process.identity(), &c)
    }
    fn live(&self, epoch: &Epoch) -> Result<()> {
        self.mirror.lease.authorize(self.token, epoch)
    }
    fn keys_preflight(&mut self) -> Result<()> {
        // the module refused before reaching the game: keys need the shared controller, never taken here
        Err(Error::new(
            "clock_keys_need_control",
            "the module did not take this clock write and the keys need the shared input controller: ask again",
        ))
    }
    fn key_step(&mut self, _action: &Action) -> Result<bool> {
        self.keys_preflight().map(|()| false)
    }
}

impl Lane {
    /// The write, when the lane can serve it: None = go through `Control` (the old way).
    pub(super) fn write(
        &self,
        process: &dyn Process,
        args: &serde_json::Map<String, Value>,
    ) -> Option<Result<Value>> {
        let (id, token, steps) = clock_request(args).ok()?;
        let aside = || {
            ASIDE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            None
        };
        let Some(mirror) = self.mirror.lock().ok().and_then(|m| m.clone()) else {
            return aside();
        };
        if mirror.stand_aside || mirror.lease.authorize(token, &mirror.epoch).is_err() {
            return aside();
        }
        // the module must serve every target before anything is journaled (as on the keys route)
        let Some(module) = module_clock_channel(&steps) else {
            return aside();
        };
        let mut journal = match self.journal.lock() {
            Ok(j) => j,
            Err(_) => {
                return Some(Err(Error::new(
                    "action_uncertain",
                    "Clock journal lock is poisoned",
                )))
            }
        };
        if journal.blocks_game(&mirror.epoch.game) {
            // an open clock request settles from a fresh read of the guard's: `Control` does that
            return aside();
        }
        SERVED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // a pause asked here is the asker's (the battery's own end pause came this way): the pause watch blames no
        // order for it and never undoes it, as for a write through `Control`
        crate::pause_guard::note_clock_write(&id, clock_pause_target(&steps));
        let mut writer = ClockWriter::new(
            LaneIo {
                process,
                mirror: &mirror,
                token,
            },
            Some(module),
        );
        let mut receipts = Vec::new();
        let mut route = "none";
        for (step_id, action) in steps {
            let r = match journal.execute(
                &step_id,
                &mirror.epoch,
                action,
                &mut writer,
                Duration::from_secs(10),
            ) {
                Ok(r) => r,
                Err(e) => return Some(Err(e)),
            };
            match serde_json::to_value(r) {
                Ok(v) => receipts.push(v),
                Err(e) => return Some(Err(Error::new("journal_failed", e.to_string()))),
            }
            if writer.route != "none" {
                route = writer.route;
            }
        }
        let mut out = clock_answer(receipts, route);
        out["control"] = json!("clock_lane");
        Some(Ok(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Identity;

    struct NoProcess;
    impl crate::memory::ReadMemory for NoProcess {
        fn read(&self, _: u64, _: usize) -> Result<Vec<u8>> {
            panic!("the lane read the game before standing aside")
        }
    }
    impl Process for NoProcess {
        fn image_base(&self) -> u64 {
            panic!("the lane read the game before standing aside")
        }
        fn check(&self) -> Result<()> {
            panic!("the lane read the game before standing aside")
        }
    }

    fn epoch() -> Epoch {
        Epoch {
            game: Identity {
                pid: 7,
                start_ticks: "1".into(),
                exe: "/g".into(),
                uid: 501,
            },
            campaign: "c:p".into(),
            player: "AAA".into(),
        }
    }
    fn ctx(date: i32) -> game::ClockContext {
        game::ClockContext {
            playthrough_id: "p".into(),
            player: "AAA".into(),
            anchors: [1, 2, 3],
            date_raw: date,
            difficulty: 2,
            historical_raw: 1,
            paused: false,
            speed: 3,
        }
    }
    fn mirror() -> Mirror {
        Mirror {
            epoch: epoch(),
            anchors: [1, 2, 3],
            playthrough: "p".into(),
            latest_date: 100,
            stand_aside: false,
            lease: LeaseView::none(epoch()),
        }
    }

    #[test]
    fn the_copy_accepts_its_own_campaign_and_refuses_any_other() {
        let m = mirror();
        let e = epoch();
        assert_eq!(m.check(Some(&e.game), &ctx(100)).unwrap().speed, 3);
        assert!(
            m.check(Some(&e.game), &ctx(101)).is_ok(),
            "a later date is the same campaign"
        );
        assert_eq!(
            m.check(Some(&e.game), &ctx(99)).unwrap_err().code,
            "ownership_changed",
            "an earlier date is a load"
        );
        let mut other = e.game.clone();
        other.pid = 8;
        assert_eq!(
            m.check(Some(&other), &ctx(100)).unwrap_err().code,
            "ownership_changed"
        );
        assert!(m.check(None, &ctx(100)).is_err());
        let mut c = ctx(100);
        c.player = "BBB".into();
        assert!(m.check(Some(&e.game), &c).is_err());
        let mut c = ctx(100);
        c.anchors = [1, 2, 4];
        assert!(m.check(Some(&e.game), &c).is_err());
    }

    #[test]
    fn a_pause_the_lane_serves_is_the_askers_and_a_speed_write_asks_none() {
        // the battery's end pause came through the lane (v1203 a18ae3c2 speedrule war, hour 60792600): the pause
        // watch blamed four orders and undid it, because only the `Control` route noted the asked pause
        let tok = "a".repeat(32);
        let pause = json!({"paused": true, "request_id": "bat-e-1", "lease_token": tok});
        let (id, _, steps) = clock_request(pause.as_object().unwrap()).unwrap();
        assert_eq!(clock_pause_target(&steps), Some(true));
        crate::pause_guard::note_clock_write(&id, clock_pause_target(&steps));
        assert_eq!(
            crate::pause_guard::take_pause_asked().as_deref(),
            Some("bat-e-1")
        );
        let speed = json!({"speed": 4, "request_id": "s1", "lease_token": tok});
        let (_, _, steps) = clock_request(speed.as_object().unwrap()).unwrap();
        assert_eq!(
            clock_pause_target(&steps),
            None,
            "a speed write asks no pause"
        );
        let both = json!({"speed": 4, "paused": false, "request_id": "s2", "lease_token": tok});
        assert_eq!(
            clock_pause_target(&clock_request(both.as_object().unwrap()).unwrap().2),
            Some(false)
        );
    }

    #[test]
    fn a_lane_without_a_copy_or_a_lease_stands_aside() {
        let dir = std::env::temp_dir().join(format!("clock-lane-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lane = Lane {
            mirror: Arc::new(Mutex::new(None)),
            journal: Arc::new(Mutex::new(Journal::open(&dir.join("clock.jsonl")).unwrap())),
        };
        let args = json!({"speed": 4, "request_id": "r1", "lease_token": "a".repeat(32)});
        let p = NoProcess;
        assert!(
            lane.write(&p, args.as_object().unwrap()).is_none(),
            "no copy: through Control"
        );
        *lane.mirror.lock().unwrap() = Some(mirror());
        assert!(
            lane.write(&p, args.as_object().unwrap()).is_none(),
            "no lease in the copy: through Control"
        );
    }
}
