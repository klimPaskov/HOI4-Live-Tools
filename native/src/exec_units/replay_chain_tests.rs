//! The open-loop replay and its chain checks: each check fails the case it names and passes its
//! answer (synthetic days), and every recorded war bed of the fixtures replays whole through the
//! real lane with every check run on it.

use serde_json::{json, Value};

use super::chain_checks::{self, Violation};
use super::replay::{self, DayRow, Recording, Replay, Sent, WorldDay};

fn sent(hour: i64, tool: &str, args: Value, verdict: &str) -> Sent {
    Sent {
        hour,
        tool: tool.into(),
        object: format!("army:{}", args["army"].as_str().unwrap_or("")),
        args,
        verdict: verdict.into(),
    }
}

fn war_day(day: i64, own: f64, enemy: f64) -> DayRow {
    let mut w = WorldDay::default();
    w.at_war.insert("ENM".into());
    w.force.insert("ENM".into(), (own, enemy, 0.0));
    DayRow {
        day,
        date: format!("d{day}"),
        world: w,
        ..Default::default()
    }
}

#[test]
fn a_day_at_war_against_an_outnumbered_enemy_needs_an_attack_or_a_priced_reason() {
    // outnumbered three to one, nothing ordered, nothing held: a failure every day
    let days = vec![war_day(1, 30.0, 10.0), war_day(2, 30.0, 10.0)];
    assert_eq!(chain_checks::attack_or_priced_reason(&days).len(), 2);
    // an enemy stronger on its border asks no attack
    assert!(chain_checks::attack_or_priced_reason(&[war_day(1, 10.0, 30.0)]).is_empty());
    // an applied offensive stands from its day on, until a fallback
    let mut d = vec![
        war_day(1, 30.0, 10.0),
        war_day(2, 30.0, 10.0),
        war_day(3, 30.0, 10.0),
    ];
    d[0].orders.push(sent(
        24,
        "hoi4_army_offensive",
        json!({"army": "A", "state_id": 5}),
        "applied",
    ));
    d[1].orders.push(sent(
        48,
        "hoi4_army_fallback",
        json!({"army": "A"}),
        "applied",
    ));
    let v = chain_checks::attack_or_priced_reason(&d);
    assert_eq!(
        v.iter().map(|x| x.date.as_str()).collect::<Vec<_>>(),
        ["d2", "d3"]
    );
    // a refused offensive is no attack in progress
    let mut d = vec![war_day(1, 30.0, 10.0)];
    d[0].orders.push(sent(
        24,
        "hoi4_army_offensive",
        json!({"army": "A"}),
        "action_not_applied",
    ));
    assert_eq!(chain_checks::attack_or_priced_reason(&d).len(), 1);
    // a hold priced by its value is a reason; one with no price is not
    let mut d = vec![war_day(1, 30.0, 10.0), war_day(2, 30.0, 10.0)];
    d[0].holds
        .push(json!({"kind": "war_held", "chosen": "held", "value": 0.4}));
    d[1].holds
        .push(json!({"kind": "root_held", "reason": "it holds"}));
    assert_eq!(chain_checks::attack_or_priced_reason(&d).len(), 1);
}

#[test]
fn a_refused_order_is_answered_within_a_day_or_fails() {
    let days = vec![
        war_day(0, 1.0, 1.0),
        war_day(1, 1.0, 1.0),
        war_day(2, 1.0, 1.0),
    ];
    let rp = |sent: Vec<Sent>, records: Vec<Value>| Replay {
        sent,
        records,
        ..Default::default()
    };
    let refused = sent(
        10,
        "hoi4_army_front",
        json!({"army": "A", "against": "ENM"}),
        "action_not_applied",
    );
    // nothing follows: a failure
    assert_eq!(
        chain_checks::order_answered(&rp(vec![refused.clone()], vec![]), &days).len(),
        1
    );
    // the same order again after a refusal that reached the game is no answer
    let again = sent(
        20,
        "hoi4_army_front",
        json!({"army": "A", "against": "ENM"}),
        "action_not_applied",
    );
    let v = chain_checks::order_answered(&rp(vec![refused.clone(), again.clone()], vec![]), &days);
    assert_eq!(v.len(), 2, "{v:?}");
    // a different order on the army within the day answers it
    let other = sent(30, "hoi4_army_fallback", json!({"army": "A"}), "applied");
    assert!(
        chain_checks::order_answered(&rp(vec![refused.clone(), other], vec![]), &days).is_empty()
    );
    // a fault row naming the army answers it
    assert!(chain_checks::order_answered(
        &rp(
            vec![refused.clone()],
            vec![json!({"kind": "fault", "army": "A", "hour": 12})]
        ),
        &days
    )
    .is_empty());
    // a busy route never reached the game: the same order again answers it
    let busy = sent(10, "hoi4_army_front", json!({"army": "A"}), "input_busy");
    let busy2 = sent(12, "hoi4_army_front", json!({"army": "A"}), "applied");
    assert!(chain_checks::order_answered(&rp(vec![busy, busy2], vec![]), &days).is_empty());
}

#[test]
fn a_division_without_a_task_over_a_day_at_war_needs_an_order_or_a_reason() {
    let mut d = vec![
        war_day(1, 1.0, 1.0),
        war_day(2, 1.0, 1.0),
        war_day(3, 1.0, 1.0),
    ];
    for r in d.iter_mut() {
        r.world.untasked.insert("d1".into(), "Army 1".into());
        r.world.untasked.insert("d2".into(), String::new());
    }
    let v = chain_checks::no_idle_division(&d);
    assert_eq!(v.len(), 2, "{v:?}");
    assert!(v[0].detail.starts_with("2 divisions"), "{v:?}");
    // a front order to the army tasks its divisions; an assignment naming the division its own
    d[1].orders.push(sent(
        48,
        "hoi4_army_front",
        json!({"army": "Army 1"}),
        "applied",
    ));
    d[1].orders.push(sent(
        48,
        "hoi4_army_assign",
        json!({"army": "Army 2", "division_ids": ["d2"]}),
        "applied",
    ));
    let v = chain_checks::no_idle_division(&d);
    assert!(
        v.is_empty(),
        "d2 untasked again on day 3 counts from day 3: {v:?}"
    );
}

#[test]
fn an_uncovered_hostile_border_is_fronted_or_its_shortfall_named() {
    let mut d = vec![war_day(1, 1.0, 1.0), war_day(2, 1.0, 1.0)];
    for r in d.iter_mut() {
        r.world.empty_borders.insert(("ENM".into(), 42));
    }
    assert_eq!(chain_checks::border_covered_or_named(&d).len(), 2);
    d[0].holds
        .push(json!({"kind": "fault", "fault": "hostile_border_uncovered", "state": 42}));
    d[1].orders.push(sent(
        48,
        "hoi4_army_front",
        json!({"army": "A", "own_states": [42]}),
        "applied",
    ));
    assert!(chain_checks::border_covered_or_named(&d).is_empty());
}

#[test]
fn every_wait_names_its_end() {
    let rp = Replay {
        records: vec![
            json!({"kind": "operation_wait", "chosen": "wait", "operation": "op1", "rule": "hold", "hour": 0, "ends_when": "its until"}),
            json!({"kind": "operation_wait", "chosen": "wait", "operation": "op2", "rule": "hold", "hour": 0}),
            json!({"kind": "operation_wait", "chosen": "wait", "operation": "op2", "rule": "hold", "hour": 30}),
            json!({"kind": "war_held", "chosen": "held", "operation": "computed:ENM", "hour": 0, "cause": {"abort_line": 0.8}}),
            json!({"kind": "root_held", "operation": "op3", "root": 4, "hour": 0}),
        ],
        ..Default::default()
    };
    let v: Vec<Violation> = chain_checks::wait_has_end(&rp);
    assert_eq!(v.len(), 2, "one row per open wait: {v:?}");
}

#[test]
fn a_battery_raw_reads_file_converts_to_a_recording() {
    let wars = json!({"player": "GER", "wars": {"wars": [{"enemy": {"tag": "POL"}, "enemy_surrender_progress": 0.1}]}, "borders": []});
    let armies = json!({"armies": [{"army": "A", "divisions": ["d1"], "states": {"5": 1}, "plan": []}], "army_groups": []});
    let lines = [
        json!({"tool": "hoi4_wars", "date": "1939.09.01.10", "body": wars}),
        json!({"tool": "hoi4_armies", "date": "1939.09.01.10", "body": armies}),
        json!({"tool": "hoi4_air", "date": "1939.09.01.11", "body": {}}),
        json!({"tool": "hoi4_wars", "date": "1939.09.02.10", "body": wars}),
        json!({"tool": "hoi4_armies", "date": "1939.09.02.10", "body": armies}),
    ]
    .iter()
    .map(|x| x.to_string())
    .collect::<Vec<_>>()
    .join("\n");
    let rec = Recording::from_raw_reads("t", &lines, json!({}));
    assert_eq!(rec.player, "GER");
    assert_eq!(rec.reads.len(), 2);
    assert_eq!(rec.wars.len(), 1, "a repeated wars body is stored once");
    assert_eq!(rec.reads[1].hour - rec.reads[0].hour, 24);
    assert_eq!(replay::date_of(rec.reads[0].hour), "1939.09.01");
    assert!(rec.lacks.iter().any(|x| x.contains("province graph")));
    let rp = replay::run(&rec);
    assert_eq!(rp.hours, 48);
    let days = replay::days(&rec, &rp);
    assert_eq!(days.len(), 2);
    // a beaten-down enemy with a division of ours on no border: no outnumbering read, no failure
    // from the force rule; the untasked division is named after a day without an order
    assert!(days[0].world.untasked.contains_key("d1"));
}

/// Every recorded war bed of the fixtures replays whole through the lane in seconds; every check
/// runs and its findings print (the failures are the lane's, reported, never a baseline).
#[test]
fn every_recorded_war_bed_replays_through_the_lane_and_the_chain_checks() {
    let beds: [(&str, &str); 7] = [
        ("war_beds_1939", include_str!("fixtures/war_beds_1939.json")),
        (
            "war_stalled_far_objective",
            include_str!("fixtures/war_stalled_far_objective.json"),
        ),
        (
            "war_three_groups_one_enemy",
            include_str!("fixtures/war_three_groups_one_enemy.json"),
        ),
        (
            "war_stretch_holder_idle",
            include_str!("fixtures/war_stretch_holder_idle.json"),
        ),
        (
            "war_group_root_redrawn_at_war",
            include_str!("fixtures/war_group_root_redrawn_at_war.json"),
        ),
        (
            "war_group_holding_another_border_s_cover",
            include_str!("fixtures/war_group_holding_another_border_s_cover.json"),
        ),
        (
            "war_structure_orders_lost_before_the_war",
            include_str!("fixtures/war_structure_orders_lost_before_the_war.json"),
        ),
    ];
    for (name, text) in beds {
        let f: Value = serde_json::from_str(text).unwrap();
        for (i, bed) in f["beds"].as_array().unwrap().iter().enumerate() {
            let rec = Recording::from_bed(&format!("{name}#{i}"), bed);
            let rp = replay::run(&rec);
            let days = replay::days(&rec, &rp);
            assert!(rp.hours > 0 && !days.is_empty(), "{name}#{i}");
            let v = chain_checks::check_all(&rp, &days);
            eprintln!(
                "REPLAY {} hours {} days {} orders {} ms {:.0} checks {:?} lacks {:?}",
                rec.name,
                rp.hours,
                days.len(),
                rp.sent.len(),
                rp.ms,
                chain_checks::tally(&v),
                rec.lacks
            );
            for x in v.iter().take(8) {
                eprintln!("  FAIL {} {} {}", x.check, x.date, x.detail);
            }
        }
    }
}

fn core_picture(p: &super::core_draft::Picture) -> crate::exec_core::Picture {
    crate::exec_core::Picture {
        hour: p.hour,
        sections: p
            .sections
            .iter()
            .map(|(k, s)| {
                (
                    k.clone(),
                    crate::exec_core::Section {
                        counter: s.counter,
                        body: s.body.clone(),
                        hour: p.hour,
                        error: s.error.clone(),
                    },
                )
            })
            .collect(),
        changed: p.changed.clone(),
        extra: p.extra.clone(),
        ..Default::default()
    }
}

/// THE RECORDER'S RECORDING REPLAYS TO THE SAME ORDERS ON THE SAME BUILD: a live-like run of the
/// core's units lane over a recorded bed's first three game days, each hour recorded (deltas: a
/// section is written only when it changed); the recording read back gives every hour's picture
/// whole, and the replay through a fresh lane gives the same orders hour by hour with the live
/// verdicts (the first order, refused live, is refused in the replay).
#[test]
fn a_recorded_run_replays_to_the_same_orders_hour_by_hour() {
    use super::recorder::{self, Recorder};
    let f: Value = serde_json::from_str(include_str!("fixtures/war_beds_1939.json")).unwrap();
    let rec = Recording::from_bed("b", &f["beds"][0]);
    let mut lane = super::core_lane::UnitsCoreLane::default();
    let mut r = Recorder::new(std::path::Path::new("/nonexistent"), 1);
    let (mut text, mut live) = (String::new(), Vec::new());
    let mut outcomes: Vec<crate::exec_core::Outcome> = Vec::new();
    let mut refused_one = None;
    let start = rec.reads[0].hour;
    for (i, read) in rec.reads.iter().enumerate().take(4) {
        let to = rec
            .reads
            .get(i + 1)
            .map_or(read.hour + 24, |x| x.hour)
            .min(start + 72);
        for hour in read.hour..to {
            let pic = core_picture(&rec.picture(hour, read));
            let d = lane.decide_with(&pic, Default::default(), &rec.plan, &outcomes);
            let line = r.line(
                &pic,
                &Default::default(),
                &Default::default(),
                &rec.plan,
                &outcomes,
                &d,
            );
            if hour > start {
                assert!(
                    line["s"].get("clock").is_none(),
                    "an unchanged section is not written again"
                );
            }
            text.push_str(&format!("{line}\n"));
            outcomes = d
                .orders
                .iter()
                .map(|o| {
                    let refuse = refused_one.is_none();
                    if refuse {
                        refused_one = Some((hour, o.args.clone()));
                    }
                    crate::exec_core::Outcome {
                        id: o.id.clone(),
                        lane: o.lane,
                        tool: o.tool.clone(),
                        hour,
                        result: if refuse {
                            crate::exec_core::Result_::Refused("action_not_applied".into())
                        } else {
                            crate::exec_core::Result_::Applied
                        },
                    }
                })
                .collect();
            live.extend(
                d.orders
                    .iter()
                    .map(|o| (hour, o.tool.clone(), o.args.clone())),
            );
        }
    }
    // the last hour's verdicts reach the recording on a closing line
    let hours = recorder::hours(&text);
    assert_eq!(hours.len() as i64, 72);
    assert!(hours
        .iter()
        .all(|h| h.pic.get("armies").is_some() && h.pic.get("wars").is_some()));
    let (_, rp) = replay::run_hours("b", &hours);
    let again: Vec<(i64, String, Value)> = rp
        .sent
        .iter()
        .map(|s| (s.hour, s.tool.clone(), s.args.clone()))
        .collect();
    assert!(!live.is_empty());
    assert_eq!(again, live, "the same build replays the same orders");
    let (h, args) = refused_one.expect("an order in three days");
    assert!(
        rp.sent
            .iter()
            .any(|s| s.hour == h && s.args == args && s.verdict == "action_not_applied"),
        "the live verdict reaches the replay"
    );
}

#[test]
fn the_recorder_is_off_in_a_campaign_unless_switched_on_and_bounded_in_size() {
    use super::recorder::{wanted, Recorder};
    let fair = json!({"mode": "fair"});
    let test = json!({"mode": "test"});
    assert!(
        wanted(None, None, &test).is_none(),
        "off without the switch"
    );
    assert!(wanted(Some("/r"), None, &test).is_some());
    assert!(
        wanted(Some("/r"), None, &json!({})).is_none(),
        "a plan without a test mode is a campaign"
    );
    assert!(
        wanted(Some("/r"), None, &fair).is_none(),
        "a FAIR campaign records nothing by default"
    );
    assert!(wanted(Some("/r"), Some("1"), &fair).is_some());
    let dir = std::env::temp_dir().join(format!("units-rec-{}", std::process::id()));
    let mut r = Recorder::new(&dir, 1);
    let big = json!({"h": 1, "pad": "x".repeat(400_000)});
    assert!(r.write(&big) > 0);
    assert!(r.write(&big) > 0);
    assert_eq!(r.write(&big), 0, "past the bound nothing more is written");
    let text = super::recorder::read_dir(&dir).concat();
    assert!(
        text.lines().last().unwrap().contains("size_bound"),
        "one closing line names the bound"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The replay command through the test runner: `REPLAY_WAR="<recording> [args]; <recording> ..."` runs it per recording and
/// prints its table (nothing without the variable). Each recording is also checked against its STORED expectation (`expect.json`
/// beside it, written by `replay_war --expect-write`, reviewed): the test fails, naming recording, check and first hour or day,
/// when a count is above what that file allows, and when the file is missing. It lists every check still above its target.
#[test]
fn replay_war_from_the_environment() {
    let Ok(cmd) = std::env::var("REPLAY_WAR") else {
        return;
    };
    let mut worse = Vec::new();
    for one in cmd.split(';').filter(|c| !c.trim().is_empty()) {
        let mut args: Vec<String> = one.split_whitespace().map(String::from).collect();
        args.push("--expect".into());
        let code = super::replay_cli::main(&args);
        assert_ne!(code, 2, "{one}: the recording cannot be read");
        if code == 3 {
            worse.push(one.trim().to_string());
        }
    }
    assert!(worse.is_empty(), "the replay is worse than its stored expectation on: {worse:?} (the EXPECT RED lines above name recording, check, count and first hour)");
}

#[test]
fn a_stored_expectation_only_ratchets_down_and_the_check_names_what_got_worse() {
    use super::replay_cli::{check_expectations, write_expectations, Measure};
    let m = |c: usize| {
        vec![Measure {
            name: "no_attack_funded_hours".into(),
            count: c,
            first: "hour 77".into(),
        }]
    };
    let p = std::env::temp_dir().join(format!("expect-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&p);
    assert!(
        check_expectations(&p, "w", &m(0)).is_err(),
        "no expectation file: red, nothing is compared with the build itself"
    );
    write_expectations(&p, "w", &m(30), false).expect("a new file takes today's counts");
    assert!(check_expectations(&p, "w", &m(30))
        .unwrap()
        .contains("above target: no_attack_funded_hours 30"));
    let e = check_expectations(&p, "w", &m(344)).unwrap_err();
    assert!(
        e.contains("recording w")
            && e.contains("no_attack_funded_hours")
            && e.contains("344")
            && e.contains("hour 77"),
        "{e}"
    );
    let e = write_expectations(&p, "w", &m(344), false).unwrap_err();
    assert!(
        e.contains("REFUSED"),
        "regenerating cannot raise the allowance: {e}"
    );
    assert!(check_expectations(&p, "w", &m(344)).is_err());
    write_expectations(&p, "w", &m(10), false).expect("lowering is free");
    assert!(
        check_expectations(&p, "w", &m(11)).is_err(),
        "the allowance fell with the count"
    );
    write_expectations(&p, "w", &m(12), true).expect("raised only with the flag");
    assert!(check_expectations(&p, "w", &m(12)).is_ok());
    let _ = std::fs::remove_file(&p);
}
