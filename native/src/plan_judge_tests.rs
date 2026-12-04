//! The operational judge's tests: small synthetic legs shaped like the recorded ones (w189a's
//! France stall, its Low Countries on schedule, a Poland on schedule, a held operation, peace) and
//! the replay entry the harness in the scratch folder drives (`E215_REPLAY`, ignored by default).
use super::*;

const H: GameHour = DAY;

fn spec(deadline_days: i64, milestones: &[(&str, i64)], stall: i64) -> Spec {
    Spec {
        id: "op_test".into(),
        start: 1000 * H,
        deadline: Some((1000 + deadline_days) * H),
        milestones: milestones
            .iter()
            .map(|(t, d)| (t.to_string(), (1000 + d) * H))
            .collect(),
        casualty_need: Some(3.0),
        stall_days: stall,
        ..Spec::default()
    }
}

fn enemy(tag: &str, owned: i64, ctl: i64, sur: f64, cap: bool, own: f64, foe: f64) -> Enemy {
    Enemy {
        tag: tag.into(),
        capitulated: cap,
        surrender: Some(sur),
        limit: 0.8,
        states_controlled: Some(ctl),
        states_owned: Some(owned),
        cas_own: Some(own),
        cas_enemy: Some(foe),
    }
}

fn army(name: &str, orders: i64, executing: bool) -> Army {
    Army {
        name: name.into(),
        divisions: 12,
        orders,
        executing,
        ..Army::default()
    }
}

/// Feeds (day, enemies) to the judge and returns (day, state, kind) of every row.
fn run(spec: &Spec, days_: &[(i64, Vec<Enemy>)], armies: &[Army]) -> Vec<(i64, String, String)> {
    let mut mem = Memory::default();
    let mut out = Vec::new();
    for (d, en) in days_ {
        let j = judge(spec, en, armies, spec.start + d * H, &mut mem);
        for (kind, _, row) in j.rows {
            out.push((
                *d,
                row["state"].as_str().unwrap().to_string(),
                kind.to_string(),
            ));
        }
    }
    out
}

fn france_like(days_: &[i64]) -> Vec<(i64, Vec<Enemy>)> {
    // no state taken, losing about two men for each one killed (w189a: 7k/2k at W+9.6)
    days_
        .iter()
        .map(|d| {
            let own = 800.0 * *d as f64;
            (
                *d,
                vec![
                    enemy("FRA", 75, 75, 0.0, false, own, own * 0.4),
                    enemy("LUX", 1, 1, 0.0, false, 100.0 * *d as f64, 20.0 * *d as f64),
                ],
            )
        })
        .collect()
}

#[test]
fn a_stalled_costly_operation_is_failing_once_its_first_milestone_is_past() {
    let s = spec(51, &[("LUX", 4)], 28);
    let rows = run(
        &s,
        &france_like(&[0, 2, 4, 6, 8, 10, 12, 14]),
        &[army("A", 1, true)],
    );
    let first = rows.iter().find(|r| r.2 == OPERATION_FAILING).unwrap();
    assert_eq!(first.1, "raised");
    // nothing before the plan's own first milestone (day 4), then two costly checks
    assert!(first.0 >= 4 && first.0 <= 8, "{rows:?}");
    // raised once, no repeats while it stays failing at the same severity
    assert_eq!(rows.iter().filter(|r| r.1 == "raised").count(), 1);
}

#[test]
fn not_started_yet_is_never_failing() {
    let s = spec(51, &[("LUX", 4)], 28);
    let rows = run(&s, &france_like(&[0, 1, 2, 3]), &[army("A", 1, true)]);
    assert!(rows.is_empty(), "{rows:?}");
}

#[test]
fn an_operation_on_schedule_raises_nothing() {
    // Low Countries shape: HOL by day 10, BEL by day 16, deadline day 30, a good exchange
    let s = spec(30, &[("HOL", 12), ("BEL", 16)], 21);
    let mut seq = Vec::new();
    for d in (0..=18).step_by(2) {
        let hol_cap = d >= 10;
        let bel_cap = d >= 16;
        let hs = if hol_cap { 1.0 } else { 0.08 * d as f64 };
        let bs = if bel_cap { 1.0 } else { 0.04 * d as f64 };
        seq.push((
            d,
            vec![
                enemy(
                    "HOL",
                    4,
                    if hol_cap { 0 } else { 4 - d / 4 },
                    hs,
                    hol_cap,
                    300.0 * d as f64,
                    1600.0 * d as f64,
                ),
                enemy(
                    "BEL",
                    4,
                    if bel_cap { 0 } else { 4 - d / 5 },
                    bs,
                    bel_cap,
                    500.0 * d as f64,
                    1200.0 * d as f64,
                ),
            ],
        ));
    }
    let rows = run(&s, &seq, &[army("A", 1, true)]);
    assert!(rows.is_empty(), "{rows:?}");
}

#[test]
fn a_held_operation_is_never_failing() {
    let mut s = spec(51, &[("LUX", 4)], 28);
    s.held = Some("waits for the navy".into());
    let rows = run(
        &s,
        &france_like(&[0, 2, 4, 6, 8, 10, 30, 50]),
        &[army("A", 1, true)],
    );
    assert!(rows.iter().all(|r| r.2 != OPERATION_FAILING), "{rows:?}");
}

#[test]
fn the_raise_clears_when_progress_recovers() {
    let s = spec(51, &[("LUX", 4)], 28);
    let mut seq = france_like(&[0, 2, 4, 6, 8, 10]);
    // day 12: Luxembourg out and French states falling, a better exchange
    for (d, cap) in [(12, 0.05), (14, 0.12)] {
        seq.push((
            d,
            vec![
                enemy("FRA", 75, 70, cap, false, 9000.0, 20000.0),
                enemy("LUX", 1, 0, 1.0, true, 1200.0, 300.0),
            ],
        ));
    }
    let rows = run(&s, &seq, &[army("A", 1, true)]);
    assert!(rows.iter().any(|r| r.1 == "raised"));
    let cleared = rows
        .iter()
        .find(|r| r.1 == "cleared" && r.2 == OPERATION_FAILING)
        .unwrap();
    assert!(cleared.0 >= 12, "{rows:?}");
}

#[test]
fn a_waiting_line_rule_is_named_and_given_its_turn() {
    // a line rule due on day 10, before the point of no return: the judge waits for it
    let s = spec(51, &[("LUX", 2)], 10);
    let mut mem = Memory::default();
    let seq = france_like(&[0, 2, 4, 6]);
    let mut last = None;
    for (d, en) in &seq {
        last = Some(judge(&s, en, &[], s.start + d * H, &mut mem));
    }
    let j = last.unwrap();
    assert_eq!(j.verdict, Verdict::Slipping);
    assert_eq!(j.evidence["expected_rule"]["can_still_help"], true);
}

#[test]
fn formations_without_an_executable_order_are_raised_after_two_checks_and_cleared() {
    let s = spec(51, &[], 28);
    let en = vec![enemy("FRA", 75, 75, 0.0, false, 0.0, 0.0)];
    let mut mem = Memory::default();
    let idle = [army("A", 0, false), army("B", 1, true)];
    let j1 = judge(&s, &en, &idle, s.start, &mut mem);
    assert!(j1.rows.is_empty());
    let j2 = judge(&s, &en, &idle, s.start + 2 * H, &mut mem);
    assert_eq!(j2.rows[0].0, OPERATION_STALLED_ORDERS);
    assert_eq!(j2.rows[0].2["evidence"]["stuck_formations"][0]["army"], "A");
    let j3 = judge(
        &s,
        &en,
        &[army("A", 1, true), army("B", 1, true)],
        s.start + 4 * H,
        &mut mem,
    );
    assert_eq!(j3.rows[0].2["state"], "cleared");
}

#[test]
fn the_row_has_one_shape() {
    let s = spec(51, &[("LUX", 4)], 28);
    let mut mem = Memory::default();
    let mut rows = Vec::new();
    for (d, en) in france_like(&[0, 2, 4, 6, 8]) {
        rows.extend(judge(&s, &en, &[], s.start + d * H, &mut mem).rows);
    }
    let r = &rows[0].2;
    for f in [
        "schema",
        "kind",
        "state",
        "operation",
        "verdict",
        "severity",
        "game_hour",
        "since_hour",
        "day",
        "checkpoint",
        "summary",
        "evidence",
        "source",
    ] {
        assert!(r.get(f).is_some(), "missing {f}");
    }
    for f in [
        "progress",
        "need",
        "lag_days",
        "days_left",
        "casualties_since_start",
        "expected_rule",
        "reasons",
    ] {
        assert!(r["evidence"].get(f).is_some(), "missing evidence.{f}");
    }
}

#[test]
fn shared_enemies_belong_to_the_operation_that_lists_them_first() {
    let low = json!({"id": "op_lowlands", "enemies": ["BEL", "HOL"]});
    let fra = json!({"id": "op_france", "enemies": ["FRA", "LUX", "BEL"]});
    let running = vec![(1usize, &low), (2usize, &fra)];
    assert_eq!(primary_enemies(&fra, 2, &running), vec!["FRA", "LUX"]);
    assert_eq!(primary_enemies(&low, 1, &running), vec!["BEL", "HOL"]);
}

#[test]
fn memory_survives_a_restart() {
    let s = spec(51, &[("LUX", 4)], 28);
    let mut mem = Memory::default();
    for (d, en) in france_like(&[0, 2, 4, 6, 8]) {
        judge(&s, &en, &[army("A", 0, false)], s.start + d * H, &mut mem);
    }
    let mut state = State::default();
    save(&mut state, "op_test", &mem);
    let back = load(&state, "op_test");
    assert_eq!(back.raised, mem.raised);
    assert_eq!(back.weights, mem.weights);
    assert_eq!(back.stalled_seen, mem.stalled_seen);
    assert!((back.progress - mem.progress).abs() < 1e-6);
    assert_eq!(back.base_own, mem.base_own);
}

/// The replay entry: `E215_REPLAY=<file.json> cargo test replay_from_env -- --ignored --nocapture`.
/// The file (built by the scratch harness from a leg's recorded snapshots) is
/// {"leg", "ops": [{"spec": {...}, "checks": [{"date", "hour", "enemies": [...], "armies": [...]}]}]}.
#[test]
#[ignore]
fn replay_from_env() {
    let Ok(path) = std::env::var("E215_REPLAY") else {
        return;
    };
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for op in v["ops"].as_array().unwrap() {
        let sp = &op["spec"];
        let spec = Spec {
            id: sp["id"].as_str().unwrap().into(),
            start: sp["start"].as_i64().unwrap(),
            deadline: sp["deadline"].as_i64(),
            milestones: sp["milestones"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|m| (m[0].as_str().unwrap().to_string(), m[1].as_i64().unwrap()))
                .collect(),
            casualty_need: sp["casualty_need"].as_f64(),
            stall_days: sp["stall_days"].as_i64().unwrap_or(7),
            checkpoint: (!sp["checkpoint"].is_null()).then(|| sp["checkpoint"].clone()),
            held: sp["held"].as_str().map(str::to_string),
            ..Spec::default()
        };
        let mut mem = Memory::default();
        for c in op["checks"].as_array().unwrap() {
            let en: Vec<Enemy> = c["enemies"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| Enemy {
                    tag: e["tag"].as_str().unwrap().into(),
                    capitulated: e["capitulated"] == json!(true),
                    surrender: e["surrender"].as_f64(),
                    limit: e["limit"].as_f64().unwrap_or(0.8),
                    states_controlled: e["states_controlled"].as_i64(),
                    states_owned: e["states_owned"].as_i64(),
                    cas_own: e["cas_own"].as_f64(),
                    cas_enemy: e["cas_enemy"].as_f64(),
                })
                .collect();
            let ar: Vec<Army> = c["armies"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| Army {
                    name: a["name"].as_str().unwrap().into(),
                    divisions: a["divisions"].as_i64().unwrap_or(0),
                    orders: a["orders"].as_i64().unwrap_or(0),
                    executing: a["executing"] == json!(true),
                    order_only: a["order_only"] == json!(true),
                    org: a["org"].as_f64(),
                    supply: a["supply"].as_f64(),
                })
                .collect();
            let j = judge(&spec, &en, &ar, c["hour"].as_i64().unwrap(), &mut mem);
            println!(
                "REPLAY {} {} {} day={} verdict={} progress={} need={} lag={} left={} ratio={} reasons={}",
                v["leg"].as_str().unwrap_or("?"),
                spec.id,
                c["date"].as_str().unwrap_or("?"),
                j.evidence["day"],
                j.verdict.word(),
                j.evidence["progress"],
                j.evidence["need"],
                j.evidence["lag_days"],
                j.evidence["days_left"],
                j.evidence["casualties_since_start"]["ratio"],
                j.evidence["reasons"]
            );
            for (_, _, row) in j.rows {
                println!("ROW {row}");
            }
        }
    }
}
