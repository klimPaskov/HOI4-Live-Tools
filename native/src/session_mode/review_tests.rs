//! Review REVIEW-TESTMODE-1210: the playing agent cannot change its own session's mode (finding 1), and time
//! spent in testing marks the run directory for good (findings 1 and 2).
use super::*;
use serde_json::Map;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("session_review_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn set(path: &Path, v: Value) -> crate::error::Result<Value> {
    let m: Map<String, Value> = v.as_object().unwrap().clone();
    crate::plan_run::merge_plan(path, &m)
}

#[test]
fn finding1_a_plan_write_never_switches_a_campaign_to_testing_or_back() {
    let d = dir("f1");
    let plan = d.join("plan.json");
    std::fs::write(&plan, r#"{"_meta":{"mode":"fair"},"goals":[]}"#).unwrap();
    let before = std::fs::read(&plan).unwrap();
    let e = set(&plan, json!({"_validator": {"mode": "test"}})).unwrap_err();
    assert_eq!(e.code, "mode_change_refused");
    assert_eq!(std::fs::read(&plan).unwrap(), before, "nothing written");
    assert_eq!(of(Some(&plan)).kind, Kind::Campaign);
    let e = set(&plan, json!({"_meta": {"mode": "meta"}})).unwrap_err();
    assert_eq!(e.code, "mode_change_refused");
    // ordinary plan edits still work
    assert!(set(&plan, json!({"goals": [1]})).is_ok());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn finding1_play_cannot_create_a_testing_plan_and_a_test_plan_cannot_become_a_campaign() {
    let d = dir("f1b");
    let plan = d.join("plan.json");
    let e = set(&plan, json!({"mode": "test"})).unwrap_err();
    assert_eq!(e.code, "mode_change_refused");
    assert!(!plan.exists());
    std::fs::write(&plan, r#"{"mode":"test"}"#).unwrap();
    let e = set(&plan, json!({"mode": null})).unwrap_err();
    assert_eq!(e.code, "mode_change_refused");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn finding1_a_directory_that_was_a_campaign_stays_one() {
    let d = dir("latch");
    let plan = d.join("plan.json");
    std::fs::write(&plan, r#"{"_meta":{"mode":"fair"}}"#).unwrap();
    assert_eq!(of(Some(&plan)).kind, Kind::Campaign);
    assert!(d.join(CAMPAIGN_LATCH).is_file());
    // even a plan rewritten on disk to test mode, or a removed plan, reads as a FAIR campaign
    std::fs::write(&plan, r#"{"_validator":{"mode":"test"}}"#).unwrap();
    let s = of(Some(&plan));
    assert_eq!((s.kind, s.rules), (Kind::Campaign, Some("fair")));
    std::fs::remove_file(&plan).unwrap();
    assert_eq!(of(Some(&plan)).kind, Kind::Campaign);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn finding2_testing_then_a_campaign_in_one_directory_is_never_clean() {
    let d = dir("f2");
    let plan = d.join("plan.json");
    std::fs::write(&plan, r#"{"mode":"test"}"#).unwrap();
    assert_eq!(of(Some(&plan)).kind, Kind::Testing);
    let m = marks(&d);
    assert_eq!(m.len(), 1);
    assert_eq!(m[0]["tool"], TESTING_MARK);
    // the operator starts a campaign in the same directory: the run is marked, not clean
    std::fs::write(&plan, r#"{"mode":"fair"}"#).unwrap();
    let st = status(Some(&d), Some(&plan));
    assert_eq!(st["session"], "campaign");
    assert_eq!(st["clean_run"], false);
    // the mark is written once
    std::fs::write(d.join(TEST_MODE_FILE), r#"{"test_mode":true}"#).unwrap();
    let _ = of(Some(&d.join("absent.json")));
    assert_eq!(
        marks(&d)
            .iter()
            .filter(|m| m["tool"] == TESTING_MARK)
            .count(),
        1
    );
    let _ = std::fs::remove_dir_all(&d);
}
