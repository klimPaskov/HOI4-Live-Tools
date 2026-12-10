//! Versioned orders (builder 218, ARCHITECTURE-AUDIT 3.3 step 4): every order the executor sends
//! carries the plan version it was derived from, and an order derived from a version that a
//! newer plan file has replaced is not sent.
//!
//! The executor reads `plan.json` once per tick and acts on that copy for the whole tick (a war
//! turn may take many seconds). The campaign reviewer (`hoi4_live/reviewer`) or a player's
//! `hoi4_plan set` can replace the file meanwhile; `_meta.version` is the version the plan store
//! writes (`hoi4_live/planner/store.py`, 1 when absent). [`PlanVersion::superseded`] is checked at
//! the single choke point (`State::act`), right before dispatch: it costs one `stat` of the file
//! per order, and a read of the file only when its modification time moved since the tick read.
//! The refused order is deferred, not failed: the next tick derives it again from the plan in
//! force (or not at all, when the new version no longer asks for it).

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The plan version a tick acts on, and the file it came from.
#[derive(Default, Debug, Clone)]
pub(crate) struct PlanVersion {
    /// `_meta.version` of the plan the tick read (1 when the plan carries none).
    pub version: u64,
    /// The plan file and its modification time at the tick's read (None in unit tests and when
    /// the plan was handed in without a file).
    file: Option<(PathBuf, Option<SystemTime>)>,
}

/// `_meta.version` of a plan, as the plan store writes it (1 when absent or not a positive integer).
pub(crate) fn version_of(plan: &Value) -> u64 {
    plan["_meta"]["version"]
        .as_u64()
        .filter(|v| *v > 0)
        .unwrap_or(1)
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

impl PlanVersion {
    /// Called right after the tick's read of `path` gave `plan`.
    pub fn read(&mut self, path: &Path, plan: &Value) {
        self.version = version_of(plan);
        self.file = Some((path.to_path_buf(), mtime(path)));
    }

    /// Why an order of this tick may not go: the file now holds a newer version. None when the
    /// file did not change, cannot be read, or holds the same or an older version.
    pub fn superseded(&self) -> Option<String> {
        let (path, at) = self.file.as_ref()?;
        let now = mtime(path);
        if now.is_none() || now == *at {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        let plan: Value = serde_json::from_slice(&bytes).ok()?;
        let newer = version_of(&plan);
        (newer > self.version).then(|| {
            format!(
                "deferred: derived from plan v{} and the plan in force is v{newer}; the next tick \
                 derives its orders from v{newer}",
                self.version
            )
        })
    }

    /// The request id's version part (`v<N>`), so every journaled order names its plan version.
    pub fn stamp(&self) -> String {
        format!("v{}", self.version.max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write(path: &Path, plan: &Value) {
        std::fs::write(path, serde_json::to_vec(plan).unwrap()).unwrap();
    }

    #[test]
    fn a_plan_without_meta_is_version_one() {
        assert_eq!(version_of(&json!({})), 1);
        assert_eq!(version_of(&json!({"_meta": {"version": 0}})), 1);
        assert_eq!(version_of(&json!({"_meta": {"version": 7}})), 7);
    }

    #[test]
    fn an_order_of_a_replaced_version_is_deferred_and_the_same_version_is_not() {
        let dir = std::env::temp_dir().join(format!(
            "plan_version_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plan.json");
        let v3 = json!({"_meta": {"version": 3}, "operations": []});
        write(&path, &v3);
        let mut pv = PlanVersion::default();
        pv.read(&path, &v3);
        assert_eq!(pv.stamp(), "v3");
        assert_eq!(pv.superseded(), None, "the file did not change");
        // rewritten with the same version (a merge that keeps _meta): not superseded
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(&path, &json!({"_meta": {"version": 3}, "speed": 3}));
        assert_eq!(pv.superseded(), None);
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(&path, &json!({"_meta": {"version": 4, "parent": 3}}));
        let why = pv.superseded().expect("v4 replaced v3");
        assert!(why.starts_with("deferred:") && why.contains("v3") && why.contains("v4"));
        // the next tick reads v4 and its orders go
        pv.read(&path, &json!({"_meta": {"version": 4}}));
        assert_eq!(pv.superseded(), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn no_file_never_refuses() {
        assert_eq!(PlanVersion::default().superseded(), None);
        assert_eq!(PlanVersion::default().stamp(), "v1");
    }
}
