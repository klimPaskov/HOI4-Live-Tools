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
//!
//! The trace (builder 264): a tick that reads a NEW version reports it once as the feed change
//! `plan_revised` (version, parent, source, trigger, summary from `_meta`), so the player, the
//! leg's `decisions.jsonl` and the reviewer see that the revision is in force; and every tick
//! relays the reviewer's new journal rows (`RUN/reviewer/journal.jsonl`: started, applied,
//! refused, dropped, folded, merged, executor_fault, kept, rolled back) as `revision_outcome`, so a
//! request's whole path is traced in the one feed. Without a reviewer the journal never appears
//! and nothing is relayed.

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
    /// Bytes of the reviewer journal already relayed (None until the first look).
    journal: Option<u64>,
}

/// The reviewer journal events that are relayed to the feed as `revision_outcome`.
const RELAYED: &[&str] = &[
    "review_started",
    "applied",
    "refused",
    "dropped",
    "no_change",
    "executor_fault",
    "no_answer",
    "folded",
    "merged",
    "budget_spent",
    "kept",
    "rolled_back",
    "rollback_failed",
];

fn cut(v: &Value, n: usize) -> Value {
    match v {
        Value::String(s) if s.chars().count() > n => {
            Value::String(s.chars().take(n).collect::<String>() + "...")
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| cut(x, n)).collect()),
        other => other.clone(),
    }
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
    /// Called right after the tick's read of `path` gave `plan`. Returns the `plan_revised` detail
    /// when this read brought a version other than the previous tick's (never on the first read).
    pub fn read(&mut self, path: &Path, plan: &Value) -> Option<Value> {
        let before = self.version;
        self.version = version_of(plan);
        self.file = Some((path.to_path_buf(), mtime(path)));
        let meta = &plan["_meta"];
        (before > 0 && before != self.version).then(|| {
            serde_json::json!({
                "version": self.version,
                "previous": before,
                "parent": meta["parent"],
                "source": meta["source"],
                "trigger": meta["trigger"],
                "operation": meta["operation"],
                "rolled_back": meta["rolled_back"],
                "summary": cut(&meta["update_summary"], 300),
                "via": "plan_version: the executor acts on the new version from this tick",
            })
        })
    }

    /// The reviewer journal rows written since the last call (complete lines only), as
    /// `revision_outcome` details. The first call only marks the end of an existing journal, so a
    /// restarted server does not relay old rows again.
    pub fn relay(&mut self, run_dir: &Path) -> Vec<Value> {
        let path = run_dir.join("reviewer").join("journal.jsonl");
        let len = std::fs::metadata(&path).map(|m| m.len()).ok();
        let Some(seen) = self.journal else {
            self.journal = Some(len.unwrap_or(0));
            return Vec::new();
        };
        let Some(len) = len else {
            return Vec::new();
        };
        let start = if len < seen { 0 } else { seen };
        if len == start {
            self.journal = Some(len);
            return Vec::new();
        }
        let Ok(bytes) = std::fs::read(&path) else {
            return Vec::new();
        };
        let tail = bytes.get(start as usize..).unwrap_or_default();
        let Some(end) = tail.iter().rposition(|b| *b == b'\n') else {
            return Vec::new();
        };
        self.journal = Some(start + end as u64 + 1);
        tail[..=end]
            .split(|b| *b == b'\n')
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .filter(|row| row["event"].as_str().is_some_and(|e| RELAYED.contains(&e)))
            .map(|row| {
                let mut out = serde_json::Map::new();
                for k in [
                    "event",
                    "trigger",
                    "kind",
                    "version",
                    "base_version",
                    "operation",
                    "why",
                    "reasoning",
                    "fault",
                    "expect",
                    "into",
                    "merged",
                    "cap",
                    "cap_source",
                    "game_date",
                ] {
                    if !row[k].is_null() {
                        out.insert(k.into(), cut(&row[k], 300));
                    }
                }
                out.insert("journal".into(), Value::from("reviewer/journal.jsonl"));
                Value::Object(out)
            })
            .collect()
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

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "plan_version_{tag}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_new_version_is_reported_once_as_plan_revised() {
        let dir = temp_dir("revised");
        let path = dir.join("plan.json");
        let mut pv = PlanVersion::default();
        assert_eq!(
            pv.read(&path, &json!({"_meta": {"version": 1}})),
            None,
            "first read"
        );
        assert_eq!(
            pv.read(&path, &json!({"_meta": {"version": 1}})),
            None,
            "same version"
        );
        let v2 = json!({"_meta": {"version": 2, "parent": 1, "source": "reviewer",
            "trigger": "rev:motorized_equipment+support_equipment",
            "update_summary": "reviewer: motorized cover 0 days / lower the floor"}});
        let change = pv.read(&path, &v2).expect("v2 is new");
        assert_eq!(change["version"], 2);
        assert_eq!(change["previous"], 1);
        assert_eq!(change["source"], "reviewer");
        assert_eq!(
            change["trigger"],
            "rev:motorized_equipment+support_equipment"
        );
        assert_eq!(pv.read(&path, &v2), None, "reported once");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_reviewer_journal_is_relayed_from_where_it_stood() {
        let dir = temp_dir("relay");
        let mut pv = PlanVersion::default();
        // no reviewer: nothing appears, nothing is relayed (executor-only runs are unchanged)
        assert!(pv.relay(&dir).is_empty());
        assert!(pv.relay(&dir).is_empty());
        std::fs::create_dir_all(dir.join("reviewer")).unwrap();
        let journal = dir.join("reviewer").join("journal.jsonl");
        std::fs::write(
            &journal,
            concat!(
                "{\"event\":\"trigger\",\"trigger\":\"rev:cp_b2_q+fuel_ratio\"}\n",
                "{\"event\":\"refused\",\"trigger\":\"rev:cp_b2_q+fuel_ratio\",\"why\":\"lint rule x: 1 errors against 0\"}\n",
                "{\"event\":\"applied\",\"version\":2,\"trigger\":\"rev:a\"}\n",
                "{\"event\":\"kept\""
            ),
        )
        .unwrap();
        let rows = pv.relay(&dir);
        assert_eq!(
            rows.len(),
            2,
            "trigger rows are not relayed, the torn last line waits"
        );
        assert_eq!(rows[0]["event"], "refused");
        assert!(rows[0]["why"].as_str().unwrap().contains("lint rule"));
        assert_eq!(rows[1]["version"], 2);
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&journal)
            .unwrap();
        std::io::Write::write_all(&mut f, b",\"version\":2}\n").unwrap();
        let rows = pv.relay(&dir);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["event"], "kept");
        assert!(pv.relay(&dir).is_empty(), "nothing new");
        // a restarted server starts at the end of an existing journal
        let mut fresh = PlanVersion::default();
        assert!(fresh.relay(&dir).is_empty());
        assert!(fresh.relay(&dir).is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn no_file_never_refuses() {
        assert_eq!(PlanVersion::default().superseded(), None);
        assert_eq!(PlanVersion::default().stamp(), "v1");
    }
}
