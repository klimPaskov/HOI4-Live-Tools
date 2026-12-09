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
        since: None,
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
            clock: sp["clock"].as_str().unwrap_or("").to_string(),
            enemies: sp["enemies"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect(),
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
                    since: e["since"].as_i64(),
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

// ---------------------------------------------------------------------------------------------
// w215a (bins/v1201-e215a, bed west1940apr, 4 Dec 2026): the judge's first live leg. Hours are
// the game's own (`hoi4_war_stats` since.raw 60797530 = 1940-05-11 11:00, the declarations);
// readings are the leg's recorded `wars.per_enemy` values at those dates.

const W215A_DECLARED: GameHour = 60797530;

fn w215a_enemy(tag: &str, owned: i64, ctl: i64, sur: f64, cap: bool, cas: (f64, f64)) -> Enemy {
    Enemy {
        limit: 0.5,
        since: Some(W215A_DECLARED),
        ..enemy(tag, owned, ctl, sur, cap, cas.0, cas.1)
    }
}

fn w215a_op(id: &str, execute_on: &str, deadline: &str, milestones: Value) -> Value {
    json!({"id": id, "execute_on": execute_on, "stall_days": if id == "op_france" { 28 } else { 21 },
        "success": {"capitulated_by": deadline, "casualty_ratio": 3.0},
        "opening": {"deadline_days": milestones}})
}

#[test]
fn w215a_the_clock_is_the_declaration_the_plan_waited_for() {
    let since = |t: &str| match t {
        "FRA" => Some(60791482), // the 1939 war: running before the operation was primed
        "HOL" | "BEL" | "LUX" => Some(W215A_DECLARED),
        _ => None,
    };
    // op_france executed at 60797615 (W+3.5); its execute_on waited for the war with Holland
    let fra = w215a_op(
        "op_france",
        "at_war_with:HOL",
        "1940.6.30",
        json!({"LUX": 4}),
    );
    let tags = vec!["FRA".to_string(), "LUX".to_string()];
    let (start, from) = clock_start(&fra, &tags, 60797615, Some(60792009), &since);
    assert_eq!(
        (start, from.as_str()),
        (W215A_DECLARED, "declaration of HOL")
    );
    // op_lowlands executed 30 hours BEFORE its declarations (execute, then declare): until a war
    // of its own is read its clock is its execution
    let low = w215a_op(
        "op_lowlands",
        "at_war_with:HOL",
        "1940.6.9",
        json!({"BEL": 16, "HOL": 12}),
    );
    let tags = vec!["BEL".to_string(), "HOL".to_string()];
    let none = |_: &str| None;
    assert_eq!(
        clock_start(&low, &tags, 60797500, Some(60791957), &none),
        (60797500, "execution".to_string())
    );
    assert_eq!(
        clock_start(&low, &tags, 60797500, Some(60791957), &since).0,
        W215A_DECLARED
    );
    // a trigger war that was already running when the operation was primed is not its clock
    let old = w215a_op("op_x", "at_war_with:FRA", "1940.6.30", json!({}));
    let only_fra = vec!["FRA".to_string()];
    assert_eq!(
        clock_start(&old, &only_fra, 60797615, Some(60792009), &since),
        (60797615, "execution".to_string())
    );
}

#[test]
fn w215a_lowlands_counts_its_capitulations() {
    // live: progress -0.0 of 0.08 .. 0.67 needed, on_track at every check, while Holland (W+7.9)
    // and Belgium (W+17.7) capitulated
    let plan = json!({"checkpoints": []});
    let op = w215a_op(
        "op_lowlands",
        "at_war_with:HOL",
        "1940.6.9",
        json!({"BEL": 16, "HOL": 12}),
    );
    let tags = vec!["BEL".to_string(), "HOL".to_string()];
    let mut exec_spec = spec_of(&plan, &op, "op_lowlands", 60797500, &tags);
    exec_spec.enemies = tags.clone();
    exec_spec.clock = "execution".into();
    let mut spec = spec_of(&plan, &op, "op_lowlands", W215A_DECLARED, &tags);
    spec.enemies = tags.clone();
    spec.clock = "declaration of HOL".into();
    let mut mem = Memory::default();
    // the first check, 8 hours after the execute and before the declarations: no war row
    let j = judge(&exec_spec, &[], &[], 60797508, &mut mem);
    assert_eq!(j.verdict, Verdict::OnTrack);
    assert_eq!(j.evidence["enemies_read"], json!(0));
    assert!(j.evidence["progress"].as_f64().unwrap().is_sign_positive());
    assert!(note("op_lowlands", &j).contains("not judged"));
    // (hour, HOL, BEL) as recorded
    let read = |h: GameHour, hol: (i64, f64, bool), bel: (i64, f64, bool)| {
        vec![
            w215a_enemy("BEL", 4, bel.0, bel.1, bel.2, (0.0, 0.0)),
            w215a_enemy("HOL", 5, hol.0, hol.1, hol.2, (0.0, 0.0)),
        ]
        .into_iter()
        .map(|e| (h, e))
        .collect::<Vec<_>>()
    };
    let checks = [
        read(60797572, (5, 0.0878, false), (4, 0.0, false)),
        read(60797625, (5, 0.1158, false), (4, 0.0013, false)),
        read(60797719, (3, 1.0, true), (4, 0.0013, false)),
        read(60797890, (2, 1.0, true), (4, 0.019, false)),
        read(60797954, (2, 1.0, true), (2, 1.0, true)),
    ];
    let mut seen = Vec::new();
    for c in &checks {
        let now = c[0].0;
        let en: Vec<Enemy> = c.iter().map(|(_, e)| e.clone()).collect();
        let j = judge(&spec, &en, &[], now, &mut mem);
        assert!(
            j.rows.iter().all(|r| r.0 != OPERATION_FAILING),
            "{:?}",
            j.rows
        );
        seen.push((
            j.evidence["day"].as_f64().unwrap(),
            j.evidence["progress"].as_f64().unwrap(),
            j.verdict,
        ));
    }
    // Holland out: its share (5 of 9 states) counts
    assert!((seen[2].1 - 0.56).abs() < 0.01, "{seen:?}");
    // W+15: Belgium's day-16 milestone is near, Holland's share stands and Belgium barely moved:
    // behind the plan's pace, so slipping (the live judge said on_track at 0 of 0.59)
    assert_eq!(seen[3].2, Verdict::Slipping, "{seen:?}");
    // Belgium out (1.7 days after its milestone): done, nothing raised
    assert_eq!((seen[4].1, seen[4].2), (1.0, Verdict::OnTrack), "{seen:?}");
}

#[test]
fn w215a_france_is_raised_on_the_plans_clock() {
    // live: raised at op day 8.67 from its execution (60797823 = W+12.2); the replay on the
    // declaration said W+9.8. On the declaration's clock the LUX milestone (day 4) is overdue by
    // more than its lead from W+8, and the first slipping check after that raises.
    let plan = json!({"checkpoints": []});
    let op = w215a_op(
        "op_france",
        "at_war_with:HOL",
        "1940.6.30",
        json!({"LUX": 4}),
    );
    let tags = vec!["FRA".to_string(), "LUX".to_string()];
    let mut spec = spec_of(&plan, &op, "op_france", W215A_DECLARED, &tags);
    spec.enemies = tags.clone();
    spec.moved = Some(60797615);
    let fra = |cas: (f64, f64)| Enemy {
        limit: 0.3,
        since: Some(60791482),
        ..enemy("FRA", 75, 75, 0.0, false, cas.0, cas.1)
    };
    let lux = |sur: f64, cas: (f64, f64)| Enemy {
        limit: 0.8,
        ..w215a_enemy("LUX", 1, 1, sur, false, cas)
    };
    // the judge's live check hours with the recorded readings (casualties: FRA since 1939, LUX
    // since the declaration)
    let checks = [
        (60797633, 0.0, (6.0, 150.0), (0.0, 0.0)),
        (60797701, 0.0, (100.0, 2000.0), (60.0, 300.0)),
        (60797761, 0.024, (233.0, 4431.0), (129.0, 677.0)),
        (60797771, 0.024, (400.0, 6000.0), (600.0, 700.0)),
        (60797823, 0.024, (1500.0, 12000.0), (2600.0, 780.0)),
    ];
    let mut mem = Memory::default();
    let mut raised = None;
    let mut last = Value::Null;
    for (h, sur, f, l) in checks {
        let j = judge(&spec, &[fra(f), lux(sur, l)], &[], h, &mut mem);
        if j.rows.iter().any(|r| r.2["state"] == "raised") {
            raised.get_or_insert(h);
        }
        last = j.evidence;
    }
    let raised = raised.expect("raised");
    let w = days(raised - W215A_DECLARED);
    assert!((8.0..=10.0).contains(&w), "raised at W+{w}");
    // the exchange counts FRA from its first reading and LUX whole; each pair is shown, so the
    // reviewer sees LUX costing more than it kills while the sum is favourable
    let lux_ev = last["enemies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["tag"] == "LUX")
        .unwrap()
        .clone();
    assert_eq!(lux_ev["casualties_since_start"]["own"], json!(2600.0));
    assert_eq!(lux_ev["casualties_since_start"]["enemy"], json!(780.0));
    assert_eq!(
        last["casualties_since_start"]["own"],
        json!(1494.0 + 2600.0)
    );
    assert_eq!(last["clock"]["start_hour"], json!(W215A_DECLARED));
}

#[test]
fn a_raise_is_updated_when_a_new_reason_joins() {
    // w215a ended still failing at 0.0 of 0.31 with no update: the severity never changed. A
    // reason joining (here the exchange turning below the plan's at two checks) updates it.
    let s = spec(51, &[("LUX", 4)], 28);
    let mut mem = Memory::default();
    let mut states = Vec::new();
    for d in [0, 2, 4, 6, 9, 11, 13, 15] {
        // favourable until day 11, then losing two for one
        let (own, foe) = if d <= 9 {
            (100.0 * d as f64, 500.0 * d as f64)
        } else {
            (
                900.0 + 3000.0 * (d - 9) as f64,
                4500.0 + 1000.0 * (d - 9) as f64,
            )
        };
        let en = vec![
            enemy("FRA", 75, 75, 0.0, false, own, foe),
            enemy("LUX", 1, 1, 0.0, false, 0.0, 0.0),
        ];
        let j = judge(&s, &en, &[], s.start + d * H, &mut mem);
        for (_, _, r) in j.rows {
            states.push((
                d,
                r["state"].as_str().unwrap().to_string(),
                r["evidence"]["reasons"].clone(),
            ));
        }
    }
    assert_eq!(
        states.iter().filter(|s| s.1 == "raised").count(),
        1,
        "{states:?}"
    );
    let up = states.iter().find(|s| s.1 == "updated").expect("updated");
    assert!(up.2.to_string().contains("losing more men"), "{states:?}");
}

#[test]
fn war_stats_since_and_losses_read_from_the_pair_relation() {
    // the shape of w215a's hoi4_war_stats at 1940-05-14 19:00 (player call)
    let stats = json!({"wars": [{"relations": [
        {"countries": [{"tag": "GER", "casualties": 765}, {"tag": "HOL", "casualties": 14603}],
         "since": {"iso": "1940-05-11 11:00", "raw": 60797530}},
        {"countries": [{"tag": "GER", "casualties": 10447}, {"tag": "POL", "casualties": 185201}],
         "since": {"iso": "1939-09-01 10:00", "raw": 60791481}}]}]});
    let wars = json!({"wars": {"wars": [{"enemy": {"tag": "HOL"}, "enemy_capitulated": false,
        "enemy_surrender_progress": 0.11, "enemy_land": {"states_controlled": 5, "states_owned": 5}}]}});
    let op = json!({"surrender_limit": {"HOL": 0.5}});
    let en = enemies_of(&op, &["HOL".to_string()], &wars, &stats, "GER");
    assert_eq!(en[0].since, Some(60797530));
    assert_eq!(
        (en[0].cas_own, en[0].cas_enemy),
        (Some(765.0), Some(14603.0))
    );
    assert_eq!(war_since(&stats, "GER", "POL"), Some(60791481));
    assert_eq!(war_since(&stats, "GER", "BEL"), None);
}

#[test]
fn pr193c_frances_stall_week_is_failing_on_the_games_own_progress() {
    // pr193c (4 Dec 2026), W0 = 1940.05.10, deadline 1940.6.30 (day 51), LUX by day 4. France's
    // enemy_surrender_progress (already the share of its 0.3 limit) and the casualties against
    // it from the snapshots: 0.273 on 06.02, 0.497 on 06.09, 0.504 on 06.16. The judge read 'on
    // track, progress 1.0' all that week: it divided the progress by the limit once more.
    let spec = spec(51, &[("LUX", 4)], 28);
    let fra = |sur: f64, own: f64, foe: f64| Enemy {
        limit: 0.3,
        ..enemy("FRA", 75, 75, sur, false, own, foe)
    };
    let lux = |cap: bool| {
        enemy(
            "LUX",
            1,
            if cap { 0 } else { 1 },
            if cap { 1.0 } else { 0.0 },
            cap,
            0.0,
            2207.0,
        )
    };
    let days_ = vec![
        (2, vec![fra(0.0, 1907.0, 90.0), lux(false)]),
        (16, vec![fra(0.0, 15926.0, 20639.0), lux(true)]),
        (23, vec![fra(0.273, 39605.0, 34799.0), lux(true)]),
        (30, vec![fra(0.497, 65986.0, 56783.0), lux(true)]),
        (37, vec![fra(0.504, 106689.0, 83461.0), lux(true)]),
    ];
    let mut mem = Memory::default();
    let mut verdicts = Vec::new();
    for (d, en) in &days_ {
        let j = judge(&spec, en, &[], spec.start + d * H, &mut mem);
        verdicts.push((
            *d,
            j.evidence["progress"].as_f64().unwrap(),
            j.evidence["state"].clone(),
        ));
    }
    let (_, p37, _) = verdicts[4].clone();
    assert!((0.50..0.52).contains(&p37), "{verdicts:?}");
    let rows = run(&spec, &days_, &[]);
    assert!(
        rows.iter()
            .any(|(d, st, k)| *d == 37 && st == "raised" && k == OPERATION_FAILING),
        "the stall week raises: {rows:?} {verdicts:?}"
    );
    assert!(
        !rows.iter().any(|(d, st, _)| *d == 30 && st == "raised"),
        "the week that took Champagne kept pace: {rows:?}"
    );
}

type Series = Vec<(i64, Vec<Enemy>)>;

/// D5 (c9 round 5): the day the abort rule would abort an operation fed `days_` (the judge
/// read failing past its point of no return at `ABORT_CHECKS` checks running), if any.
fn rule_abort_day(spec: &Spec, days_: &[(i64, Vec<Enemy>)]) -> Option<i64> {
    let mut mem = Memory::default();
    let mut run_ = 0;
    for (d, en) in days_ {
        let j = judge(spec, en, &[], spec.start + d * H, &mut mem);
        run_ = no_return_run(run_, &j);
        if run_ >= ABORT_CHECKS {
            return Some(*d);
        }
    }
    None
}

/// D5's FALSIFIER on the judge's own regression set: the abort rule must abort none of the
/// operations that later succeeded (the Low Countries on schedule, the France leg that recovered
/// after a raise, w215a's Low Countries as recorded). The stalled, costly France leg run on to
/// its lost deadline is aborted (the rule is not inert). The count is the decision's number.
#[test]
fn d5_the_abort_rule_aborts_no_known_winner() {
    let mut winners: Vec<(&str, Spec, Series)> = Vec::new();
    // the Low Countries on schedule (an_operation_on_schedule_raises_nothing)
    let mut seq = Vec::new();
    for d in (0..=18).step_by(2) {
        let (hol_cap, bel_cap) = (d >= 10, d >= 16);
        seq.push((
            d,
            vec![
                enemy(
                    "HOL",
                    4,
                    if hol_cap { 0 } else { 4 - d / 4 },
                    if hol_cap { 1.0 } else { 0.08 * d as f64 },
                    hol_cap,
                    300.0 * d as f64,
                    1600.0 * d as f64,
                ),
                enemy(
                    "BEL",
                    4,
                    if bel_cap { 0 } else { 4 - d / 5 },
                    if bel_cap { 1.0 } else { 0.04 * d as f64 },
                    bel_cap,
                    500.0 * d as f64,
                    1200.0 * d as f64,
                ),
            ],
        ));
    }
    winners.push((
        "on_schedule",
        spec(30, &[("HOL", 12), ("BEL", 16)], 21),
        seq,
    ));
    // the France leg raised failing that recovered (the_raise_clears_when_progress_recovers),
    // then went on to win: France out by day 30
    let mut seq = france_like(&[0, 2, 4, 6, 8, 10]);
    for (d, cap, ctl) in [
        (12, 0.05, 70),
        (14, 0.12, 66),
        (18, 0.3, 55),
        (24, 0.6, 40),
        (30, 1.0, 30),
    ] {
        seq.push((
            d,
            vec![
                enemy("FRA", 75, ctl, cap, cap >= 1.0, 9000.0, 20000.0),
                enemy("LUX", 1, 0, 1.0, true, 1200.0, 300.0),
            ],
        ));
    }
    winners.push(("recovered", spec(51, &[("LUX", 4)], 28), seq));
    // w215a's Low Countries as recorded (w215a_lowlands_counts_its_capitulations)
    let plan = json!({"checkpoints": []});
    let op = w215a_op(
        "op_lowlands",
        "at_war_with:HOL",
        "1940.6.9",
        json!({"BEL": 16, "HOL": 12}),
    );
    let tags = vec!["BEL".to_string(), "HOL".to_string()];
    let mut low = spec_of(&plan, &op, "op_lowlands", W215A_DECLARED, &tags);
    low.enemies = tags;
    let read = |h: GameHour, hol: (i64, f64, bool), bel: (i64, f64, bool)| {
        (
            (h - W215A_DECLARED) / H,
            vec![
                w215a_enemy("BEL", 4, bel.0, bel.1, bel.2, (0.0, 0.0)),
                w215a_enemy("HOL", 5, hol.0, hol.1, hol.2, (0.0, 0.0)),
            ],
        )
    };
    let seq = vec![
        read(60797572, (5, 0.0878, false), (4, 0.0, false)),
        read(60797625, (5, 0.1158, false), (4, 0.0013, false)),
        read(60797719, (3, 1.0, true), (4, 0.0013, false)),
        read(60797890, (2, 1.0, true), (4, 0.019, false)),
        read(60797954, (2, 1.0, true), (2, 1.0, true)),
    ];
    winners.push(("w215a_lowlands", low, seq));
    let false_aborts: Vec<(&str, i64)> = winners
        .iter()
        .filter_map(|(n, s, seq)| rule_abort_day(s, seq).map(|d| (*n, d)))
        .collect();
    eprintln!(
        "D5 falsifier: {} false aborts of {} known winners {false_aborts:?}",
        false_aborts.len(),
        winners.len()
    );
    assert!(false_aborts.is_empty(), "{false_aborts:?}");
    // the plain reading (failing at two checks running, the point of no return not asked)
    // aborts the leg that recovered: why the rule asks for it
    let naive = winners
        .iter()
        .filter(|(_, s, seq)| {
            let mut mem = Memory::default();
            let mut n = 0;
            seq.iter().any(|(d, en)| {
                let j = judge(s, en, &[], s.start + d * H, &mut mem);
                n = if j.verdict == Verdict::Failing {
                    n + 1
                } else {
                    0
                };
                n >= ABORT_CHECKS
            })
        })
        .count();
    eprintln!("D5 falsifier: failing at two checks without the point of no return: {naive}");
    assert_eq!(naive, 1);
    // the stall run on to its lost deadline is aborted, and not before its point of no return
    let s = spec(51, &[("LUX", 4)], 28);
    let days_: Vec<i64> = (0..=50).step_by(2).collect();
    let day = rule_abort_day(&s, &france_like(&days_));
    eprintln!("D5: the stalled France leg is aborted on day {day:?} of 51");
    assert!(day.is_some_and(|d| d > 8 && d < 51), "{day:?}");
}
