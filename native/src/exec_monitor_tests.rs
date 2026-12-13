use super::*;
use serde_json::{json, Value};

fn cases() -> Value {
    serde_json::from_str(include_str!("exec_monitor_cases.json")).expect("the cases parse")
}

/// Field equality as the Python wrote it: numbers within a tolerance, everything else exact.
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-6,
        _ => a == b,
    }
}

fn plan_of(case: &Value) -> Option<&Value> {
    Some(&case["plan"]).filter(|p| !p.is_null())
}

#[test]
fn the_rule_tables_load_and_the_constants_match_the_monitor() {
    let r = rules();
    assert!(r.is_object(), "rules.json parses");
    let c = &r["idle_constants"];
    assert!(same(&c["PP_STEP"], &json!(PP_STEP)));
    assert!(same(&c["PP_CAP"], &json!(PP_CAP)));
    assert!(same(&c["XP_STEP"], &json!(XP_STEP)));
    assert!(war_only("battle_being_lost"));
    assert!(!war_only("province_overstacked"));
    assert!(regime_bound("checkpoint_missed"));
    assert_eq!(subject_kind("army_without_order"), Some("army"));
}

#[test]
fn the_idle_facts_match_the_monitor_case_by_case() {
    for case in cases()["idle"].as_array().expect("idle cases") {
        let name = case["name"].as_str().unwrap_or_default();
        let got = idle_facts(&case["snapshot"], plan_of(case));
        let want = case["rows"].as_array().expect("rows");
        assert_eq!(got.len(), want.len(), "{name}: row count");
        for (g, w) in got.iter().zip(want) {
            let key = key_of(g);
            let mut g = g.clone();
            g["key"] = json!(key);
            let (go, wo) = (g.as_object().expect("row"), w.as_object().expect("row"));
            let mut gk: Vec<&String> = go.keys().collect();
            let mut wk: Vec<&String> = wo.keys().collect();
            gk.sort();
            wk.sort();
            assert_eq!(gk, wk, "{name}: fields of {}", w["key"]);
            for (field, wv) in wo {
                assert!(
                    same(&go[field], wv),
                    "{name}: {} {field}: got {} want {wv}",
                    w["key"],
                    go[field]
                );
            }
        }
    }
}

#[test]
fn the_political_power_level_is_the_saved_pick_or_the_plan_reserve_plus_one_step() {
    let snap = json!({"politics": {"political_power": 10.0, "saving_for": {"cost": 200}}});
    assert!(same(&json!(pp_level(&snap, None)), &json!(350.0)));
    let plan =
        json!({"horizons": [{"targets": {"pp_reserve": 100}}, {"targets": {"pp_reserve": 400}}]});
    assert!(same(&json!(pp_level(&snap, Some(&plan))), &json!(550.0)));
    assert!(same(&json!(pp_level(&json!({}), None)), &json!(PP_STEP)));
}

#[test]
fn the_spells_follow_the_monitor_and_an_unread_slot_neither_starts_nor_ends_one() {
    let mut idle = IdleRows::new();
    for step in cases()["spells"].as_array().expect("spells") {
        let days = step["game_days"].as_f64();
        let rows = idle.step(&step["snapshot"], days, None);
        let want = step["rows"].as_object().expect("rows by key");
        assert_eq!(rows.len(), want.len(), "day {days:?}: row count");
        for r in &rows {
            let key = r["key"].as_str().expect("key");
            let w = &want[key];
            assert!(w.is_object(), "day {days:?}: unexpected row {key}");
            for field in ["idle", "since", "days_idle"] {
                assert!(
                    same(&r[field], &w[field]),
                    "day {days:?} {key} {field}: got {} want {}",
                    r[field],
                    w[field]
                );
            }
            let read = if r["idle"].is_null() { "unread" } else { "ok" };
            assert_eq!(r["read"], json!(read), "{key}");
            assert!(r["lane"].is_string(), "{key} has a lane");
        }
        // idle rows first, the longest spell first, then by key
        for pair in rows.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let (ia, ib) = (a["idle"] == json!(true), b["idle"] == json!(true));
            assert!(ia >= ib, "idle rows sort first");
            if ia == ib {
                let (da, db) = (
                    a["days_idle"].as_f64().unwrap_or(0.0),
                    b["days_idle"].as_f64().unwrap_or(0.0),
                );
                assert!(
                    da > db || (da == db && a["key"].as_str() < b["key"].as_str()),
                    "sort order"
                );
            }
        }
    }
}

#[test]
fn the_date_of_game_days_is_the_monitor_calendar() {
    assert_eq!(date_of_days(0.0), "0.01.01");
    assert_eq!(date_of_days(1936.0 * 365.0 + 31.0 + 1.5), "1936.02.02");
    assert_eq!(date_of_days(1936.0 * 365.0 + 364.0), "1936.12.31");
    let hour = game_hour("1936.01.01.00").expect("date");
    assert_eq!(date_of_days(days_of_hour(hour)), "1936.01.01");
}

#[test]
fn the_moot_causes_match_the_monitor_case_by_case() {
    for case in cases()["moot"].as_array().expect("moot cases") {
        let code = case["code"].as_str().expect("code");
        let subject = case["subject"].as_str();
        let snap = &case["snapshot"];
        assert_eq!(
            regime(snap).unwrap_or(Value::Null),
            case["regime"],
            "{code}: regime"
        );
        if let Some(read) = snap["wars"].get("at_war") {
            assert_eq!(
                read.as_bool(),
                case["at_war"].as_bool(),
                "{code}: the case's war is the picture's"
            );
        }
        // a changed regime is a previous signature that differs from the picture's
        let prev = if case["regime_changed"] == json!(true) {
            Some(json!(["a previous regime", true]))
        } else {
            Some(case["regime"].clone()).filter(|r| !r.is_null())
        };
        let got = moot_cause(code, subject, snap, prev.as_ref());
        assert_eq!(got, case["cause"].as_str(), "{code} {subject:?}");
    }
}

#[test]
fn the_rule_lookup_follows_the_monitor_order() {
    let r = rules();
    let idle = rule_for("idle:research_slot:1");
    assert_eq!(idle["lane"], json!("research"));
    assert_eq!(idle["class"], json!("idling"));
    assert_eq!(idle["deadline_war_days"], json!(1));
    assert_eq!(
        // RULES[name] first: the alert has its own rule
        rule_for("game_alert:free_military_factories"),
        r["issue_rules"]["free_military_factories"]
    );
    assert_eq!(
        rule_for("game_alert:operative_recruitable:x"),
        r["alert_rules"]["operative_recruitable"]
    );
    assert_eq!(rule_for("game_alert:some_mod_alert"), r["default_rule"]);
    assert_eq!(
        rule_for("duty:battle_being_lost:11"),
        r["issue_rules"]["battle_being_lost"]
    );
    assert_eq!(
        rule_for("research_slot_idle:2"),
        r["issue_rules"]["research_slot_idle"]
    );
    assert_eq!(rule_for("no_such_class"), r["default_rule"]);
    let (days, why) = deadline_days("no_such_class", false);
    assert_eq!(days, 30);
    assert!(!why.is_empty(), "every deadline carries its reason");
}

#[test]
fn an_idle_row_is_overdue_past_its_deadline_and_the_core_facts_are_high() {
    let row = json!({"fact": "research_slot", "subject": "1", "idle": true, "days_idle": 2.0});
    assert!(idle_overdue(&row, false));
    assert_eq!(idle_severity(&row), "high");
    let pp = json!({"fact": "political_power", "subject": null, "idle": true, "days_idle": 20.0, "at_cap": false});
    assert!(idle_overdue(&pp, true));
    assert!(!idle_overdue(&pp, false));
    assert_eq!(idle_severity(&pp), "medium");
    assert_eq!(
        idle_severity(&json!({"fact": "political_power", "at_cap": true})),
        "high"
    );
}

#[test]
fn issues_open_is_stale_when_the_lag_passes_twice_the_gap_or_the_war_differs() {
    let h = |t: &str| game_hour(t).expect("date");
    let dates = [h("1940.06.20.01"), h("1940.06.27.01")];
    assert_eq!(dates[1] - dates[0], 168);
    let s = staleness(&dates, None, h("1940.07.04.01"), Some(false), Some(false));
    assert_eq!((s.lag, s.gap, s.stale), (168, Some(168), false));
    let s = staleness(&dates, None, h("1940.07.11.02"), Some(false), Some(false));
    assert_eq!((s.lag, s.stale), (337, true));
    assert!(s.text().contains("337 game hours behind (gap 168)"));
    assert!(issues_stale(
        &dates,
        h("1940.07.04.01"),
        Some(false),
        Some(true)
    ));
    assert!(!issues_stale(&dates, h("1940.07.04.01"), None, Some(true)));
}

#[test]
fn the_watch_reports_staleness_once_per_change_of_state() {
    let h = |t: &str| game_hour(t).expect("date");
    let mut w = IssuesWatch::default();
    w.saw(h("1940.06.20.01"), h("1940.06.21.01"));
    let (s, note) = w.check(h("1940.06.21.01"), Some(true), Some(true));
    assert_eq!(s.gap, Some(24));
    assert!(!s.stale && note.is_none());
    let (s, note) = w.check(h("1940.06.23.02"), Some(true), Some(true));
    assert!(s.stale && note.is_some());
    assert!(w
        .check(h("1940.06.23.03"), Some(true), Some(true))
        .1
        .is_none());
    w.saw(h("1940.06.23.03"), h("1940.06.23.03"));
    let (s, note) = w.check(h("1940.06.23.04"), Some(true), Some(true));
    assert!(!s.stale && note.is_some());
}
