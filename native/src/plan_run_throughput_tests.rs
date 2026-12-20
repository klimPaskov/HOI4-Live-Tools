//! Executor throughput: the tick's snapshot, many lanes per tick, the per-object
//! claim, the input meter, the clock-driven wait and the pace at the gate.
use super::*;
use std::cell::{Cell, RefCell};

const START: GameHour = 60_000_000;

/// Every call is recorded; an order is Verified, by command (`in_process` in the reply) or by
/// mouse; `hoi4_overview` reads the clock, which moves `step` hours a read.
struct Game {
    calls: RefCell<Vec<(String, Value)>>,
    by_command: bool,
    hour: Cell<GameHour>,
    step: GameHour,
}
impl Game {
    fn new(by_command: bool) -> Self {
        Self {
            calls: RefCell::new(Vec::new()),
            by_command,
            hour: Cell::new(START),
            step: 0,
        }
    }
    fn count(&self, name: &str) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == name)
            .count()
    }
    fn orders(&self) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|(_, a)| a.get("request_id").is_some())
            .count()
    }
}
impl Tools for Game {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        if name == "hoi4_overview" {
            let now = self.hour.get();
            self.hour.set(now + self.step);
            return Ok(json!({"date": {"raw": now}}));
        }
        if args.get("request_id").is_some() {
            return Ok(if self.by_command {
                json!({"receipt": {"status": "Verified"}, "in_process": {"backend": "inprocess"}})
            } else {
                json!({"receipt": {"status": "Verified"}})
            });
        }
        Ok(json!({}))
    }
}

fn two_picks() -> Value {
    json!({"politics": [
        {"id": "a", "category": "government", "slot": 0, "idea": "idea_a"},
        {"id": "b", "category": "government", "slot": 1, "idea": "idea_b"}]})
}

#[test]
fn orders_by_command_share_one_tick_and_a_mouse_order_ends_it() {
    // w92b, t1939o: one acting lane a tick, about two ticks a game day at war
    let game = Game::new(true);
    let mut state = State::default();
    let out = tick(&mut state, &game, &two_picks(), "l", START).unwrap();
    assert!(matches!(out, Tick::Acted(_)), "{out:?}");
    assert_eq!(
        game.count("hoi4_politics_choose"),
        2,
        "both picks by command in one tick"
    );
    assert!(
        state.sched.more.iter().any(|l| l.contains("idea_")),
        "the second pick's line is reported too: {:?}",
        state.sched.more
    );
    assert_eq!(state.sched.ticks, 1);
    // by mouse: one input sequence a tick's rounds (the input sweep serves only lanes that have
    // waited, see pr9b_replayed_...)
    let game = Game::new(false);
    let mut state = State::default();
    tick(&mut state, &game, &two_picks(), "l", START).unwrap();
    assert_eq!(game.count("hoi4_politics_choose"), 1);
    assert_eq!(game.orders(), 1, "one mouse order a tick");
    // the plan can keep one acting lane a tick
    let game = Game::new(true);
    let mut state = State::default();
    let mut plan = two_picks();
    plan["scheduler"] = json!({"many_lanes": false});
    tick(&mut state, &game, &plan, "l", START).unwrap();
    assert_eq!(game.count("hoi4_politics_choose"), 1);
}

#[test]
fn the_sweep_offers_the_lanes_whose_last_turn_needed_no_input() {
    let game = Game::new(true);
    let mut state = State::default();
    let plan = two_picks();
    state.sched.begin_tick(START);
    state.sched.lane_input.insert("fast:politics", false);
    let mut lines = Vec::new();
    sweep(&mut state, &game, &plan, "l", START, &mut lines).unwrap();
    assert_eq!(
        game.count("hoi4_politics_choose"),
        1,
        "one sweep turn a lane"
    );
    assert_eq!(lines.len(), 1, "{lines:?}");
    // a lane whose last turn needed the input waits for the scheduler's order
    state.sched.begin_tick(START + 1);
    state.sched.lane_input.insert("fast:politics", true);
    let mut lines = Vec::new();
    sweep(&mut state, &game, &plan, "l", START + 1, &mut lines).unwrap();
    assert_eq!(game.count("hoi4_politics_choose"), 1);
    assert!(lines.is_empty());
}

#[test]
fn two_lanes_never_order_the_same_object_in_one_tick() {
    let game = Game::new(true);
    let mut state = State::default();
    state.sched.begin_tick(START);
    let order = json!({"army": "Army 1", "state_id": 64});
    state.sched.cur_lane = "war";
    let (ok, _) = state
        .act(&game, "l", "hoi4_army_front", order.clone(), "w")
        .unwrap();
    assert!(ok);
    // the same lane may order its army again in its turn
    let (ok, _) = state
        .act(&game, "l", "hoi4_army_plan", order.clone(), "w")
        .unwrap();
    assert!(ok);
    state.sched.cur_lane = "hold";
    let (ok, why) = state
        .act(&game, "l", "hoi4_army_area_defense", order.clone(), "h")
        .unwrap();
    assert!(!ok && why.starts_with("deferred: army:Army 1"), "{why}");
    assert!(state.sched.deferred);
    assert_eq!(game.orders(), 2, "the deferred order was not sent");
    assert!(
        state.failures.is_empty() && state.failed_run.is_empty(),
        "a deferral is not a failure"
    );
    // the next tick it goes out
    state.sched.begin_tick(START + 1);
    state.sched.cur_lane = "hold";
    let (ok, _) = state
        .act(&game, "l", "hoi4_army_area_defense", order, "h")
        .unwrap();
    assert!(ok);
    // a slot is an object within its family: a research slot is not a law seat
    let keys = claim_keys("hoi4_research_start", &json!({"slot": 0, "tech": "t"}));
    let seat = claim_keys(
        "hoi4_politics_choose",
        &json!({"category": "government", "slot": 0, "idea": "i"}),
    );
    assert!(keys.iter().all(|k| !seat.contains(k)), "{keys:?} {seat:?}");
    assert_eq!(
        claim_keys("hoi4_air_mission", &json!({"wings": ["JG 1", "JG 2"]})),
        vec!["wing:JG 1".to_string(), "wing:JG 2".to_string()]
    );
}

#[test]
fn an_identical_order_goes_once_a_tick_whichever_turn_sends_it() {
    // a lane offered again while it sends orders by command never repeats an order in the tick
    let game = Game::new(true);
    let mut state = State::default();
    state.sched.begin_tick(START);
    let order = json!({"line": 2, "equipment": "infantry_equipment_1", "factories": 14});
    let opened = open_turn(&mut state, "balance", START);
    let (ok, _) = state
        .act(&game, "l", "hoi4_production_set", order.clone(), "b")
        .unwrap();
    assert!(ok);
    close_turn(&mut state, "balance", opened, Some("x".into()));
    let _ = open_turn(&mut state, "balance", START);
    let (ok, why) = state
        .act(&game, "l", "hoi4_production_set", order.clone(), "b")
        .unwrap();
    assert!(!ok && why.contains("sent in this tick already"), "{why}");
    assert_eq!(game.orders(), 1);
    state.sched.begin_tick(START + 1);
    let _ = open_turn(&mut state, "balance", START + 1);
    let (ok, _) = state
        .act(&game, "l", "hoi4_production_set", order, "b")
        .unwrap();
    assert!(ok, "the next tick reads the game again and may send it");
}

#[test]
fn a_deferred_turn_is_quiet_and_the_lane_waits_for_the_next_tick() {
    let mut state = State::default();
    state.sched.begin_tick(START);
    let opened = open_turn(&mut state, "hold", START);
    state.sched.deferred = true;
    state.last_ok = Some(false);
    let (result, input) = close_turn(&mut state, "hold", opened, Some("hold: false".into()));
    assert_eq!(result, None);
    assert!(!input);
    assert!(state.sched.tick_turned.contains("hold"));
    assert!(!state.sched.deferred);
}

#[test]
fn the_meter_tells_an_order_by_command_from_one_by_mouse() {
    let mouse = Game::new(false);
    let command = Game::new(true);
    let before = input_calls();
    let m = Metered { inner: &mouse };
    m.call("hoi4_armies", &json!({})).unwrap();
    assert_eq!(input_calls(), before, "a memory read needs no input");
    m.call(
        "hoi4_production_set",
        &json!({"request_id": "r", "lease_token": "l"}),
    )
    .unwrap();
    assert_eq!(input_calls(), before + 1, "a mouse order");
    m.call("hoi4_politics_options", &json!({"lease_token": "l"}))
        .unwrap();
    assert_eq!(input_calls(), before + 2, "a read through a panel");
    let orders = in_process_orders();
    let c = Metered { inner: &command };
    c.call(
        "hoi4_production_set",
        &json!({"request_id": "r", "lease_token": "l"}),
    )
    .unwrap();
    assert_eq!(input_calls(), before + 2, "an order by command");
    assert_eq!(in_process_orders(), orders + 1);
    assert!(reply_in_process(
        &json!({"receipt": {}, "result": {"backend": "inprocess"}})
    ));
    assert!(!reply_in_process(
        &json!({"receipt": {}, "in_process": null})
    ));
}

#[test]
fn the_snapshot_is_shared_and_an_order_forgets_only_what_its_family_moves() {
    let game = Game::new(true);
    let reads = TickReads {
        inner: &game,
        seen: Default::default(),
        forgotten: Default::default(),
        dirty: Default::default(),
        made: Default::default(),
        stop_at: None,
        clock_at: Default::default(),
        picture: None,
        stale_at: Default::default(),
    };
    for _ in 0..3 {
        reads.call("hoi4_armies", &json!({})).unwrap();
        reads.call("hoi4_events", &json!({})).unwrap();
        reads.call("hoi4_production_lines", &json!({})).unwrap();
    }
    assert_eq!(game.count("hoi4_armies"), 1);
    assert_eq!(game.count("hoi4_events"), 1, "every memory read is shared");
    // a production order: the production lines again, the armies and events from the snapshot
    reads
        .call("hoi4_production_set", &json!({"request_id": "r"}))
        .unwrap();
    reads.call("hoi4_armies", &json!({})).unwrap();
    reads.call("hoi4_events", &json!({})).unwrap();
    reads.call("hoi4_production_lines", &json!({})).unwrap();
    assert_eq!(game.count("hoi4_armies"), 1);
    assert_eq!(game.count("hoi4_events"), 1);
    assert_eq!(game.count("hoi4_production_lines"), 2);
    // an order outside the known families (a decision may open an event) forgets everything
    reads
        .call("hoi4_decision_take", &json!({"request_id": "d"}))
        .unwrap();
    reads.call("hoi4_armies", &json!({})).unwrap();
    reads.call("hoi4_events", &json!({})).unwrap();
    assert_eq!(game.count("hoi4_armies"), 2);
    assert_eq!(game.count("hoi4_events"), 2);
    // a read through a panel is never shared
    for _ in 0..2 {
        reads
            .call("hoi4_politics_options", &json!({"lease_token": "l"}))
            .unwrap();
    }
    assert_eq!(game.count("hoi4_politics_options"), 2);
    assert!(read_survives("hoi4_air_mission", "hoi4_production_lines"));
    assert!(!read_survives("hoi4_air_mission", "hoi4_air"));
    assert!(!read_survives("hoi4_air_attach", "hoi4_armies"));
    assert!(read_survives("hoi4_research_start", "hoi4_armies"));
    assert!(!read_survives("hoi4_research_start", "hoi4_research"));
    assert!(read_survives("hoi4_army_move", "hoi4_province_graph"));
    // p10a: an army's order keeps the economy, research and air reads (13 supply
    // reads in one tick of 10-19 army orders)
    for read in [
        "hoi4_supply",
        "hoi4_states",
        "hoi4_stockpile",
        "hoi4_trade",
        "hoi4_research",
    ] {
        assert!(read_survives("hoi4_army_plan", read), "{read}");
    }
    for read in [
        "hoi4_armies",
        "hoi4_wars",
        "hoi4_battles",
        "hoi4_events",
        "hoi4_alerts",
    ] {
        // an army's order keeps the tick's land reads; the next tick's read
        // verifies it, and `claim_keys` keeps a second lane off the ordered army
        assert!(read_survives("hoi4_army_offensive", read), "{read}");
    }
    // F2: a read is shared for the tick while the game is within READ_SHARE_HOURS of it
    assert!(read_shared(Some(10), Some(10 + READ_SHARE_HOURS - 1)));
    assert!(!read_shared(Some(10), Some(10 + READ_SHARE_HOURS)));
    assert!(read_shared(None, Some(99)));
}

#[test]
fn a_run_with_nothing_to_do_looks_again_on_the_next_game_hour() {
    let mut game = Game::new(true);
    game.step = 1;
    let mut state = State::default();
    let at = Wall::now();
    let now = wait_next_hour(&mut state, &game, START, Duration::from_secs(5));
    assert!(now > START);
    assert!(at.elapsed() < Duration::from_secs(1), "no fixed sleep");
    // a clock that stands still (a paused game) waits the longest wait only
    let still = Game::new(true);
    let mut state = State::default();
    let at = Wall::now();
    let now = wait_next_hour(&mut state, &still, START, Duration::from_millis(250));
    assert_eq!(now, START);
    assert!(at.elapsed() >= Duration::from_millis(250));
}

#[test]
fn the_gate_shows_ticks_and_lane_turns_per_game_day() {
    let game = Game::new(true);
    let mut state = State::default();
    let plan = two_picks();
    for day in 0..4 {
        tick(&mut state, &game, &plan, "l", START + day * DAY).unwrap();
    }
    let rows = lane_turns(&state, START + 4 * DAY);
    let pace = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "ticks")
        .cloned()
        .unwrap();
    assert_eq!(pace["ticks"], 4);
    assert_eq!(pace["ticks_per_day"], 1.0);
    assert!(pace["lane_turns_per_day"].as_f64().unwrap() > 1.0, "{pace}");
    let politics = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["lane"] == "politics")
        .cloned()
        .unwrap();
    assert_eq!(politics["input"], false, "{politics}");
    assert!(politics["per_day"].is_number(), "{politics}");
    assert_eq!(politics["starved"], false);
}

#[test]
fn while_an_operation_runs_the_war_is_offered_before_a_fast_lanes_mouse_order() {
    // w92c: 11 operation turns in 33 war days; a fast lane's mouse order ends the
    // tick's rounds, so it must not come before the operation's turn
    let game = Game::new(false);
    let mut state = State::default();
    state.done.insert("op:op_x:prep".into(), START);
    state.done.insert("op:op_x:ready".into(), START);
    state.done.insert("op:op_x:exec".into(), START);
    let mut plan = two_picks();
    plan["war"] = json!({"enabled": true});
    // the operation the memory names is in the plan (one the plan does not hold leaves no
    // executor state)
    plan["operations"] = json!([{"id": "op_x", "enemies": ["ENM"]}]);
    tick(&mut state, &game, &plan, "l", START).unwrap();
    assert_eq!(
        game.count("hoi4_politics_choose"),
        1,
        "the fast lane still acts"
    );
    assert_eq!(
        state.sched.war_tick,
        Some(state.sched.tick_no),
        "the war was offered in the round the mouse order ended"
    );
    // without an operation the fast lanes keep their place ahead of the war
    let game = Game::new(false);
    let mut state = State::default();
    tick(&mut state, &game, &plan, "l", START).unwrap();
    assert_eq!(game.count("hoi4_politics_choose"), 1);
    assert_ne!(state.sched.war_tick, Some(state.sched.tick_no));
}

#[test]
fn war_turns_by_command_take_none_of_the_lanes_input_share() {
    let mut round = super::Round::default();
    for h in 0..10 {
        round.war_acted(h, false);
    }
    assert!(
        !round.lanes_owed(10),
        "ten war turns by command, no input tick taken"
    );
    for h in 10..10 + WAR_SHARE as GameHour {
        round.war_acted(h, true);
    }
    assert!(
        round.lanes_owed(20),
        "the input turns still have their share"
    );
    // the day's bound holds whatever the war's turns were
    let mut round = super::Round::default();
    round.lanes_turn(0);
    round.war_acted(1, false);
    assert!(round.lanes_owed(DAY));
}

/// An executing operation (the done-memory keys `plan_operation` reads).
fn executing(state: &mut State) {
    state.done.insert("op:op_x:prep".into(), START);
    state.done.insert("op:op_x:ready".into(), START);
    state.done.insert("op:op_x:exec".into(), START);
}

#[test]
fn while_an_operation_executes_the_war_is_offered_in_every_tick_even_when_the_lanes_are_owed() {
    // w101b, w101c, p101b: a tick at war lasts 0.7-0.8 game days, so the lanes were
    // owed after every input tick and the war had at best every other tick (0.27-0.43 acting war
    // ticks a war day)
    let game = Game::new(false);
    let mut state = State::default();
    executing(&mut state);
    state.round.lanes_turn(START - 2 * DAY);
    assert!(state.round.lanes_owed(START));
    let mut plan = two_picks();
    plan["war"] = json!({"enabled": true});
    // the operation the memory names is in the plan (one the plan does not hold leaves no
    // executor state)
    plan["operations"] = json!([{"id": "op_x", "enemies": ["ENM"]}]);
    tick(&mut state, &game, &plan, "l", START).unwrap();
    assert_eq!(
        state.sched.war_tick,
        Some(state.sched.tick_no),
        "the war was offered although the lanes were owed"
    );
    assert_eq!(
        game.count("hoi4_politics_choose"),
        1,
        "the lanes still have the tick's input"
    );
}

#[test]
fn a_fast_lane_s_input_turn_is_the_lanes_tick_so_the_war_has_the_input_next() {
    // p101b: the fast lanes and the fairness returned before the pass's own
    // `lanes_turn`, the lanes stayed owed and five ticks went by without a war turn (353 h)
    let game = Game::new(false);
    let mut state = State::default();
    executing(&mut state);
    state.round.lanes_turn(START - 2 * DAY);
    let mut plan = two_picks();
    plan["war"] = json!({"enabled": true});
    // the operation the memory names is in the plan (one the plan does not hold leaves no
    // executor state)
    plan["operations"] = json!([{"id": "op_x", "enemies": ["ENM"]}]);
    tick(&mut state, &game, &plan, "l", START).unwrap();
    assert_eq!(game.count("hoi4_politics_choose"), 1);
    assert!(
        !state.round.lanes_owed(START),
        "the fast lane's mouse order was the lanes' tick"
    );
}

#[test]
fn by_command_alone_the_war_s_mouse_orders_wait_and_its_orders_by_command_go() {
    let game = Game::new(false);
    let metered = Metered { inner: &game };
    let mut state = State::default();
    let args = json!({"category": "government", "slot": 0, "idea": "idea_a"});
    note_tool_input("hoi4_politics_choose", true);
    state.sched.input_yield = true;
    let (ok, why) = state
        .act(&metered, "l", "hoi4_politics_choose", args.clone(), "t")
        .unwrap();
    assert!(!ok);
    assert!(
        why.starts_with("deferred: the lanes have this tick's input"),
        "{why}"
    );
    assert_eq!(game.orders(), 0, "nothing was sent");
    assert!(state.failures.is_empty(), "a deferral is no failure");
    assert_eq!(state.sched.yielded, 1);
    // a tool whose last order went by command is sent at once
    note_tool_input("hoi4_politics_choose", false);
    let (ok, _) = state
        .act(&metered, "l", "hoi4_politics_choose", args.clone(), "t")
        .unwrap();
    assert!(ok);
    assert_eq!(game.orders(), 1);
    // the meter records what the order cost: by mouse here
    assert_eq!(tool_last_input("hoi4_politics_choose"), Some(true));
    // outside the yield the mouse order goes
    state.sched.input_yield = false;
    let (ok, _) = state
        .act(&metered, "l", "hoi4_politics_choose", args, "t2")
        .unwrap();
    assert!(ok);
    assert_eq!(game.orders(), 2);
}

/// (c11p: 'execute Armee Nord' deferred six times behind lane input):
/// an operation's execute and a declaration go even while the war's turn runs by command alone.
#[test]
fn c11p_replayed_an_execute_and_a_declaration_are_never_deferred_behind_lane_input() {
    let game = Game::new(false);
    let metered = Metered { inner: &game };
    let mut state = State::default();
    note_tool_input("hoi4_army_plan", true);
    note_tool_input("hoi4_diplomacy_act", true);
    state.sched.input_yield = true;
    // a plan's other orders still wait
    let (ok, why) = state
        .act(
            &metered,
            "l",
            "hoi4_army_plan",
            json!({"army": "Armee Nord", "prepare": true}),
            "t",
        )
        .unwrap();
    assert!(
        !ok && why.starts_with("deferred: the lanes have this tick's input"),
        "{why}"
    );
    let (ok, why) = state
        .act(
            &metered,
            "l",
            "hoi4_army_plan",
            json!({"army": "Armee Nord", "execute": true}),
            "t",
        )
        .unwrap();
    assert!(ok, "{why}");
    let (ok, why) = state
        .act(
            &metered,
            "l",
            "hoi4_diplomacy_act",
            json!({"action": "declare_war", "country": "POL", "confirm": "declare_war"}),
            "t",
        )
        .unwrap();
    assert!(ok, "{why}");
    assert_eq!(game.orders(), 2);
    assert_eq!(state.sched.yielded, 1);
}

#[test]
fn a_slow_panel_read_stands_for_its_span_at_war_and_an_order_of_its_family_forgets_it() {
    let game = Game::new(false);
    let cache = std::cell::RefCell::new(SlowCache::new());
    let failed = std::cell::RefCell::new(SlowFailed::new());
    let read = |now: GameHour, args: Value| {
        SlowReads {
            inner: &game,
            cache: &cache,
            failed: &failed,
            now,
            on: true,
        }
        .call("hoi4_politics_options", &args)
        .unwrap();
    };
    let seat = json!({"category": "government", "slot": 0, "lease_token": "l"});
    let day0 = (START / DAY) * DAY;
    read(day0 + 1, seat.clone());
    read(
        day0 + 20,
        json!({"category": "government", "slot": 0, "lease_token": "other"}),
    );
    assert_eq!(
        game.count("hoi4_politics_options"),
        1,
        "one read a game day"
    );
    read(
        day0 + 20,
        json!({"category": "government", "slot": 1, "lease_token": "l"}),
    );
    assert_eq!(
        game.count("hoi4_politics_options"),
        2,
        "another seat is another read"
    );
    read(day0 + DAY, seat.clone());
    assert_eq!(
        game.count("hoi4_politics_options"),
        3,
        "a new game day reads again"
    );
    // a politics order forgets the seats' answers
    SlowReads {
        inner: &game,
        cache: &cache,
        failed: &failed,
        now: day0 + DAY + 1,
        on: true,
    }
    .call("hoi4_politics_choose", &json!({"request_id": "r"}))
    .unwrap();
    read(day0 + DAY + 2, seat.clone());
    assert_eq!(game.count("hoi4_politics_options"), 4);
    // the diplomacy view stands a quarter day: a declaration reads it by the hour it is due
    assert!(slow_fresh(day0, day0 + 5, DAY / 4));
    assert!(!slow_fresh(day0, day0 + DAY / 4, DAY / 4));
    // off (peace, or scheduler.slow_reads false): every read is fresh
    SlowReads {
        inner: &game,
        cache: &cache,
        failed: &failed,
        now: day0 + DAY + 3,
        on: false,
    }
    .call("hoi4_politics_options", &seat)
    .unwrap();
    assert_eq!(game.count("hoi4_politics_options"), 5);
    // a memory read is not one of them
    assert!(slow_key("hoi4_states", &json!({})).is_none());
}

#[test]
fn the_watchdog_names_the_war_step_s_longest_wait_and_what_ran_instead() {
    let mut watch = WarWatch::default();
    watch.offered(START, true, DAY);
    watch.acted(START);
    watch.spent("fast factories", 3.2);
    watch.spent("fair mio_lines", 3.9);
    watch.offered(START + 10, true, DAY);
    assert_eq!(watch.over, 0);
    watch.spent("issue production", 13.1);
    watch.offered(START + 10 + 353, true, DAY);
    watch.acted(START + 10 + 353);
    let row = watch.row().unwrap();
    assert_eq!(row["kind"], "war_idle");
    assert_eq!(row["over"], 1);
    assert_eq!(row["longest_hours"], 353);
    assert_eq!(row["limit_hours"], DAY);
    assert!(
        row["instead"]
            .as_str()
            .unwrap()
            .starts_with("issue production 13.1 s"),
        "{row}"
    );
    assert_eq!(row["longest_acted_hours"], 363);
    // outside an executing operation nothing is counted
    watch.offered(START + 2000, false, DAY);
    watch.offered(START + 4000, true, DAY);
    assert_eq!(watch.row().unwrap()["over"], 1);
    // the gate reads it in lane_turns
    let mut state = State::default();
    state.sched.war_watch = watch;
    let rows = lane_turns(&state, START + 4000);
    assert!(rows
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["kind"] == "war_idle" && r["over"] == 1));
}

/// A war step whose every call is one order that takes 0.6 s.
fn slow_order_step(
    state: &mut State,
    tools: &dyn Tools,
    _plan: &Value,
    lease: &str,
    _now: GameHour,
) -> Result<Option<String>> {
    std::thread::sleep(Duration::from_millis(600));
    let n = state.seq;
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_politics_choose",
        json!({"category": "government", "slot": n, "idea": format!("idea_{n}")}),
        "w",
    )?;
    Ok(Some(format!("order {n}: {ok} {why}")))
}

#[test]
fn a_war_burst_of_mouse_orders_gives_the_tick_back_once_half_a_game_day_has_passed() {
    // w101b: one 84-second war burst ran 164 game hours
    let mut game = Game::new(false);
    game.step = 7;
    let mut state = State {
        last_hour: START,
        ..Default::default()
    };
    let plan = json!({"war": {"enabled": true}});
    let out = war_burst_for(&mut state, &game, &plan, "l", START, slow_order_step, 30)
        .unwrap()
        .unwrap();
    assert!(
        (2..16).contains(&game.orders()),
        "{} orders: {out}",
        game.orders()
    );
}

#[test]
fn when_the_ticks_stand_a_day_apart_the_war_s_waiting_mouse_orders_have_the_next_tick() {
    // p126a, w126a: ticks 20-75 game hours apart found the lanes a day late every
    // time, so every war turn ran by command alone and its mouse orders never had an input turn
    let mut round = super::Round::default();
    round.lanes_turn(START);
    assert!(round.lanes_owed(START + 40), "a day late at the next tick");
    // the war's turn by command alone deferred an order that needs the input
    round.war_waits = true;
    assert!(
        !round.lanes_owed(START + 80),
        "the war has this tick's input whatever the hours say"
    );
    // its input turn ran: the lanes are owed again (the share alternates)
    round.war_waits = false;
    round.war_acted(START + 80, true);
    assert!(round.lanes_owed(START + 120));
}

/// The Game with one open event (one option) and a war to read.
struct EventGame {
    game: Game,
}
impl Tools for EventGame {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name == "hoi4_events" {
            self.game
                .calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            return Ok(json!({"events": [
                {"event": "news.234", "options": [{"name": "ok"}]}]}));
        }
        self.game.call(name, args)
    }
}

#[test]
fn at_war_a_refused_event_answer_waits_while_the_war_s_mouse_orders_wait() {
    let game = EventGame {
        game: Game::new(false),
    };
    let mut state = State {
        war_active: true,
        ..Default::default()
    };
    // the answer was refused before (the ledger's failures in a row) and rests no longer
    state.failed_run.insert(
        r#"hoi4_event_choose {"event":"news.234","option":0}"#.to_string(),
        (2, "input_readback_failed: event answered".to_string()),
    );
    state.round.war_waits = true;
    let plan = json!({});
    tick(&mut state, &game, &plan, "l", START).unwrap();
    assert_eq!(
        game.game.count("hoi4_event_choose"),
        0,
        "the war's waiting orders go first"
    );
    // once the war had its turn the answer goes again
    state.round.war_waits = false;
    tick(&mut state, &game, &plan, "l", START + 1).unwrap();
    assert_eq!(game.game.count("hoi4_event_choose"), 1);
}

/// Refuses every read of `failing` (after counting it).
struct Refusing {
    game: Game,
    failing: &'static str,
}
impl Tools for Refusing {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if name == self.failing && args.get("request_id").is_none() {
            self.game
                .calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            return Err(Error::new("input_readback_failed", "the view did not open"));
        }
        if name == "hoi4_event_choose" {
            self.game
                .calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            return Ok(json!({"receipt": {"status": "NotApplied"}}));
        }
        self.game.call(name, args)
    }
}

#[test]
fn a_failed_slow_read_stands_doubling_and_a_refused_order_does_not_forget_it() {
    // w126a: two diplomacy views failed their read-back 13-17 s in every tick
    let game = Refusing {
        game: Game::new(false),
        failing: "hoi4_diplomacy",
    };
    let cache = std::cell::RefCell::new(SlowCache::new());
    let failed = std::cell::RefCell::new(SlowFailed::new());
    let call = |now: GameHour, name: &str, args: Value| {
        SlowReads {
            inner: &game,
            cache: &cache,
            failed: &failed,
            now,
            on: true,
        }
        .call(name, &args)
    };
    let den = json!({"country": "DEN", "lease_token": "l"});
    let t0 = (START / DAY) * DAY;
    assert!(call(t0, "hoi4_diplomacy", den.clone()).is_err());
    let err = call(t0 + 2, "hoi4_diplomacy", den.clone()).unwrap_err();
    assert_eq!(
        err.code, "input_readback_failed",
        "the failure is answered again"
    );
    assert_eq!(
        game.game.count("hoi4_diplomacy"),
        1,
        "not read again in its span"
    );
    // the span over: read again; failed twice: it stands twice as long
    assert!(call(t0 + DAY / 4, "hoi4_diplomacy", den.clone()).is_err());
    assert_eq!(game.game.count("hoi4_diplomacy"), 2);
    assert!(call(t0 + DAY / 4 + DAY / 4, "hoi4_diplomacy", den.clone()).is_err());
    assert_eq!(
        game.game.count("hoi4_diplomacy"),
        2,
        "the second failure stands longer"
    );
    assert_eq!(slow_failed_rest(DAY / 4, 2), DAY / 2);
    assert_eq!(slow_failed_rest(DAY, 9), SLOW_FAILED_MAX);
    // another country's view is another read
    assert!(call(
        t0 + 1,
        "hoi4_diplomacy",
        json!({"country": "NOR", "lease_token": "l"})
    )
    .is_err());
    assert_eq!(game.game.count("hoi4_diplomacy"), 3);
    // a refused event answer forgets nothing; a verified one would
    let _ = call(
        t0 + DAY / 4 + DAY / 4 + 1,
        "hoi4_event_choose",
        json!({"request_id": "r", "event": "news.234"}),
    );
    assert!(call(t0 + DAY / 4 + DAY / 4 + 2, "hoi4_diplomacy", den).is_err());
    assert_eq!(game.game.count("hoi4_diplomacy"), 3);
}

#[test]
fn the_watchdog_line_names_what_held_the_war_step_and_the_orders_that_waited() {
    let mut watch = WarWatch::default();
    watch.offered(START, true, DAY);
    watch.acted(START);
    assert!(watch.blocker(START + 10).is_none());
    watch.spent("event answers refused", 13.0);
    watch.spent("politics", 19.3);
    watch.deferred(6);
    watch.offered(START + 75, true, DAY);
    let line = watch.blocker(START + 75).unwrap();
    assert!(
        line.contains("no acting war turn for 75 game hours"),
        "{line}"
    );
    assert!(
        line.contains("politics 19.3 s, event answers refused 13.0 s"),
        "{line}"
    );
    assert!(
        line.contains("6 war order(s) waited for the input"),
        "{line}"
    );
    watch.offered(START + 119, true, DAY);
    watch.acted(START + 119);
    assert!(watch.blocker(START + 120).is_none(), "it acted again");
    let row = watch.row().unwrap();
    assert_eq!(row["longest_acted_hours"], 119);
    assert_eq!(row["acted_deferred"], 6);
    assert!(row["acted_instead"]
        .as_str()
        .unwrap()
        .starts_with("politics"));
}

#[test]
fn every_war_day_without_a_war_turn_is_named_with_its_cause() {
    // p141b: 51 of 84 war days without an acting war turn, read after the leg
    let mut watch = WarWatch::default();
    let d0 = START - START.rem_euclid(DAY);
    // day 0: a turn that acted
    watch.roll(d0 + 1, true);
    watch.offered(d0 + 1, true, DAY);
    watch.acted(d0 + 1);
    // day 1: a turn that looked and found nothing due: no silence, and no watchdog alarm
    watch.roll(d0 + DAY + 1, true);
    watch.offered(d0 + DAY + 1, true, DAY);
    watch.looked(d0 + DAY + 1);
    // day 2: two ticks, the war never offered (politics took the wall)
    watch.roll(d0 + 2 * DAY + 1, true);
    watch.spent("politics", 21.0);
    watch.roll(d0 + 2 * DAY + 12, true);
    // day 3: offered, every order deferred
    watch.roll(d0 + 3 * DAY + 1, true);
    watch.offered(d0 + 3 * DAY + 1, true, DAY);
    watch.deferred(3);
    // day 6: no tick reached days 4 and 5
    watch.roll(d0 + 6 * DAY + 1, true);
    // day 7: at peace, no turn: not a war day
    watch.roll(d0 + 7 * DAY + 1, false);
    watch.roll(d0 + 8 * DAY + 1, false);
    let row = watch.row().unwrap();
    assert_eq!(row["war_days"], 7, "{row}");
    assert_eq!(row["silent_days"], 5, "{row}");
    let silent = row["silent"].as_array().unwrap();
    let days: Vec<i64> = silent
        .iter()
        .map(|s| s["day"].as_i64().unwrap() - d0 / DAY)
        .collect();
    assert_eq!(days, [2, 3, 4, 5, 6], "{row}");
    let cause = |i: usize| silent[i]["cause"].as_str().unwrap().to_string();
    assert!(
        cause(0).contains("not offered in 2 tick(s)") && cause(0).contains("politics 21.0 s"),
        "{}",
        cause(0)
    );
    assert!(
        cause(1).contains("3 war order(s) waited for the input"),
        "{}",
        cause(1)
    );
    assert!(cause(2).contains("no executor tick"), "{}", cause(2));
    // a turn that looked restarts the watchdog's clock while nothing waits
    let mut watch = WarWatch::default();
    watch.offered(START, true, DAY);
    watch.acted(START);
    watch.offered(START + 20, true, DAY);
    watch.looked(START + 20);
    assert!(watch.blocker(START + 30).is_none());
    watch.deferred(1);
    watch.looked(START + 40);
    assert!(watch.blocker(START + 50).is_some(), "an order waits");
}

#[test]
fn an_overdue_war_takes_the_input_instead_of_waiting_for_its_next_tick() {
    // p129b: 126 game hours without an acting war turn, its orders waiting behind the lanes
    let mut watch = WarWatch::default();
    watch.offered(START, true, DAY);
    watch.acted(START);
    assert!(!watch.overdue(START + DAY));
    watch.deferred(2);
    watch.offered(START + DAY + 1, true, DAY);
    assert!(watch.overdue(START + DAY + 1));
    // owed lanes put the war's turn on command alone, unless the war is overdue
    assert!(by_command_turn(true, true, false, false, false));
    assert!(!by_command_turn(true, true, false, false, true));
    assert!(!by_command_turn(true, false, false, false, false));
    assert!(!by_command_turn(true, true, true, false, false));
    watch.acted(START + DAY + 1);
    assert!(!watch.overdue(START + DAY + 2));
}

/// A war step with two orders: Army A's mode (its tool last needed the input) and a wing's
/// mission (by command); each behind its own skip timer.
fn mode_then_wing(
    state: &mut State,
    tools: &dyn Tools,
    _plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !state.skipped(now, "tmode", "A") {
        state.skip(now, "tmode", "A", 2 * DAY);
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_plan",
            json!({"army": "A", "mode": "rush"}),
            "op",
        )?;
        return Ok(Some(format!("mode A: {ok} {why}")));
    }
    if !state.skipped(now, "twing", "W") {
        state.skip(now, "twing", "W", DAY);
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_air_mission",
            json!({"wing": "W", "mission": "cas"}),
            "op",
        )?;
        return Ok(Some(format!("wing W: {ok} {why}")));
    }
    Ok(None)
}

#[test]
fn a_deferred_war_order_keeps_its_turn_and_the_order_behind_it_goes_in_the_same_burst() {
    // w129a: Army Group 2's rush order was deferred at W-0.2 ('the lanes have this
    // tick's input'); its mode timer stood two days for the order never sent; Verified at W+5.4
    let game = Game::new(true);
    let metered = Metered { inner: &game };
    let mut state = State::default();
    note_tool_input("hoi4_army_plan", true);
    note_tool_input("hoi4_air_mission", false);
    state.sched.input_yield = true;
    let out = war_burst_for(
        &mut state,
        &metered,
        &json!({}),
        "l",
        START,
        mode_then_wing,
        30,
    )
    .unwrap()
    .unwrap();
    assert!(out.contains("wing W: true"), "{out}");
    assert_eq!(game.count("hoi4_air_mission"), 1, "the wing's order went");
    assert_eq!(game.count("hoi4_army_plan"), 0, "the mode waited");
    assert!(
        !state.skipped(START, "tmode", "A"),
        "the deferred order's timer is put back: it is decided again first"
    );
    assert!(
        state.skipped(START, "twing", "W"),
        "the sent order keeps its"
    );
    // the war's next input turn sends it
    state.sched.input_yield = false;
    war_burst_for(
        &mut state,
        &metered,
        &json!({}),
        "l",
        START + 1,
        mode_then_wing,
        30,
    )
    .unwrap();
    assert_eq!(game.count("hoi4_army_plan"), 1);
}

/// Three wings' missions by command, one a call.
fn three_wings(
    state: &mut State,
    tools: &dyn Tools,
    _plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    for w in ["X", "Y", "Z"] {
        if !state.skipped(now, "twing", w) {
            state.skip(now, "twing", w, DAY);
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_air_mission",
                json!({"wing": w, "mission": "cas"}),
                "op",
            )?;
            return Ok(Some(format!("wing {w}: {ok} {why}")));
        }
    }
    Ok(None)
}

#[test]
fn a_burst_rations_only_the_orders_that_need_the_input() {
    // orders by command take milliseconds: `war.burst_orders` counts the mouse orders only
    let plan = json!({"war": {"burst_orders": 1}});
    let game = Game::new(true);
    let metered = Metered { inner: &game };
    let mut state = State::default();
    war_burst_for(&mut state, &metered, &plan, "l", START, three_wings, 30).unwrap();
    assert_eq!(game.count("hoi4_air_mission"), 3, "all three by command");
    // by mouse the budget holds: one order
    let game = Game::new(false);
    let metered = Metered { inner: &game };
    let mut state = State::default();
    war_burst_for(&mut state, &metered, &plan, "l", START, three_wings, 30).unwrap();
    assert_eq!(game.count("hoi4_air_mission"), 1, "one mouse order");
}

/// every order is by mouse and takes 2.1 s (more than TICK_BUDGET), like the cut8
/// ticks' fleet, occupation and war orders.
struct SlowMouse(Game);
impl Tools for SlowMouse {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if args.get("request_id").is_some() {
            std::thread::sleep(Duration::from_millis(2100));
        }
        self.0.call(name, args)
    }
}

#[test]
fn pr8b_replayed_after_a_slow_mouse_order_the_sweep_still_turns_the_quiet_lanes_and_the_pass_ends()
{
    // pr8b: 193 of 250 ticks lasted over 2 s and turned a median 8 lanes; the sweep's
    // budget ran from the tick's start, so after the mouse order it offered nothing, the pass
    // never came round (no pass offer 1939.04-07) and 49-51 lanes starved
    let game = SlowMouse(Game::new(false));
    let mut state = State::default();
    // the module is up: orders by command have gone before (the sweep runs only then)
    IN_PROCESS_ORDERS.with(|c| c.set(c.get() + 1));
    let plan = two_picks();
    let pass = lanes(&plan, false);
    // every other pass lane's last turn needed no input (they were quiet by memory before); the
    // politics lane holds the plan's mouse picks
    for (name, _) in pass.iter().filter(|(n, _)| *n != "politics") {
        state.sched.lane_input.insert(name, false);
    }
    let out = tick(&mut state, &game, &plan, "l", START).unwrap();
    assert!(matches!(out, Tick::Acted(_)), "{out:?}");
    assert_eq!(game.0.orders(), 1, "one mouse order a tick");
    let turned = pass
        .iter()
        .filter(|(n, _)| state.sched.tick_turned.contains(n))
        .count();
    assert!(
        turned + 2 >= pass.len(),
        "the quiet lanes had their turn after the slow order: {turned} of {}",
        pass.len()
    );
    // the pass's cursor moved over every lane served since the pass began: the pass ends in this
    // tick or the next (which serves what the input order of this one left)
    let ended_first = state.sched.pass_ended;
    // the next tick serves it and the pass ends
    let out = tick(&mut state, &game, &plan, "l", START + 1).unwrap();
    assert!(matches!(out, Tick::Acted(_)), "{out:?}");
    assert!(
        ended_first || state.sched.pass_ended,
        "every lane served: the pass ends (cursor {})",
        state.round.cursor
    );
}

#[test]
fn the_sweep_serves_the_longest_waiting_lane_first() {
    let pass = lanes(&json!({}), false);
    let mut turns: HashMap<&'static str, GameHour> = HashMap::new();
    for (i, (name, _)) in pass.iter().enumerate() {
        turns.insert(name, START + i as GameHour);
    }
    // the last lane of the pass waited longest; one lane never had a turn
    let last = pass[pass.len() - 1].0;
    turns.insert(last, START - 500);
    let never = pass[3].0;
    turns.remove(never);
    let order: Vec<&str> = sweep_order(&pass, &turns).iter().map(|l| l.0).collect();
    assert_eq!(order[0], never);
    assert_eq!(order[1], last);
    assert_eq!(order[2], pass[0].0, "the pass's order among the rest");
}

#[test]
fn pr8a_replayed_a_costly_failure_rests_longer_each_time_and_a_given_up_one_keeps_its_cost() {
    // pr8a: the fleet's 60 s mouse order failed on its deadline 9 times in a game year (540 s of
    // 1242 s wall): its rest was the same 60 game days each time
    let first = ledger_rest(false, 1, 60, false);
    let second = ledger_rest(false, 2, 60, false);
    let third = ledger_rest(false, 3, 60, false);
    assert_eq!(first.1, Rest::Costly);
    assert!(second.0 >= 2 * first.0, "{first:?} {second:?}");
    assert!(third.0 >= 2 * second.0, "{second:?} {third:?}");
    let given_up = ledger_rest(false, GIVE_UP_AFTER, 60, false);
    assert!(given_up.0 >= third.0, "{given_up:?} {third:?}");
    // a cheap failure keeps its old rests
    assert_eq!(
        ledger_rest(false, GIVE_UP_AFTER, 0, false).0,
        ledger_rest(false, GIVE_UP_AFTER, 1, false).0
    );
}

#[test]
fn a_starved_lane_that_needs_the_input_says_why_it_was_not_served() {
    let mut state = State::default();
    state.sched.pass_names = ["politics", "trade"].into_iter().collect();
    state.sched.turns.insert("politics", START);
    state.sched.turns.insert("trade", START);
    state.sched.lane_input.insert("politics", true);
    state.sched.lane_input.insert("trade", false);
    state.sched.ticks = 10;
    state.sched.first_hour = Some(START);
    let rows = lane_turns(&state, START + 10 * DAY);
    let row = |n: &str| {
        rows.as_array()
            .unwrap()
            .iter()
            .find(|r| r["lane"] == n)
            .unwrap()
            .clone()
    };
    assert_eq!(row("politics")["starved"], true);
    assert!(row("politics")["unserved"]
        .as_str()
        .unwrap()
        .starts_with("needs the input"));
    assert!(row("trade")["unserved"].is_null());
}

/// Mouse orders of 1.2 s (pr9b's quick panel orders: occupation law, air wing, train).
struct QuickMouse(Game);
impl Tools for QuickMouse {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if args.get("request_id").is_some() {
            std::thread::sleep(Duration::from_millis(1200));
        }
        self.0.call(name, args)
    }
}

/// A plan whose pass lanes by mouse have waited: politics (two picks) and the given lanes' last
/// turns two game days ago, each by the input.
fn waited_by_mouse(state: &mut State, plan: &Value) {
    for (name, _) in lanes(plan, false) {
        state.sched.turns.insert(name, START - 2 * DAY);
        state.sched.lane_input.insert(name, true);
    }
}

#[test]
fn pr9b_replayed_after_the_rounds_input_order_a_waiting_input_lane_has_another_within_the_yield() {
    // pr9b: 235 input orders in 233 ticks, one a tick; 106 input ticks ended under
    // 3 s with 153 s unused while all 16 lanes starved at the end were input lanes
    let plan = two_picks();
    let ready = |state: &mut State| {
        state.sched.begin_tick(START);
        waited_by_mouse(state, &plan);
    };
    // the rounds' input order took 1.2 s: 1.8 s left holds another 1.2 s round
    let game = QuickMouse(Game::new(false));
    let mut state = State::default();
    ready(&mut state);
    let mut lines = Vec::new();
    let at = Wall::now();
    let started = at - Duration::from_millis(1200);
    input_sweep(
        &mut state,
        &game,
        &plan,
        "l",
        START,
        started,
        Duration::from_millis(1200),
        &mut lines,
    )
    .unwrap();
    assert_eq!(
        game.0.orders(),
        1,
        "the waiting politics lane's pick by mouse: {lines:?}"
    );
    assert!(
        started.elapsed() < RUN_YIELD + Duration::from_millis(300),
        "the tick stays within the run's yield: {:?}",
        started.elapsed()
    );
    // a 2.1 s order leaves 0.9 s: nothing more in this tick
    let game = QuickMouse(Game::new(false));
    let mut state = State::default();
    ready(&mut state);
    let started = Wall::now() - Duration::from_millis(2100);
    input_sweep(
        &mut state,
        &game,
        &plan,
        "l",
        START,
        started,
        Duration::from_millis(2100),
        &mut lines,
    )
    .unwrap();
    assert_eq!(game.0.orders(), 0);
    // a lane turned within INPUT_SWEEP_WAIT keeps the pass's order
    let game = QuickMouse(Game::new(false));
    let mut state = State::default();
    ready(&mut state);
    state.sched.turns.insert("politics", START - DAY);
    input_sweep(
        &mut state,
        &game,
        &plan,
        "l",
        START,
        Wall::now(),
        Duration::ZERO,
        &mut lines,
    )
    .unwrap();
    assert_eq!(game.0.orders(), 0);
    // while the war's mouse orders wait for their input turn, the war keeps the input
    let game = QuickMouse(Game::new(false));
    let mut state = State::default();
    ready(&mut state);
    state.round.war_waits = true;
    input_sweep(
        &mut state,
        &game,
        &plan,
        "l",
        START,
        Wall::now(),
        Duration::ZERO,
        &mut lines,
    )
    .unwrap();
    assert_eq!(game.0.orders(), 0);
    // in a whole tick: the fast lane's pick in the rounds, then the waiting lanes in the input sweep
    // (the plan can keep one input order a tick: `scheduler.input_rounds: false`)
    let game = QuickMouse(Game::new(false));
    let mut state = State::default();
    waited_by_mouse(&mut state, &plan);
    tick(&mut state, &game, &plan, "l", START).unwrap();
    assert!(
        state.sched.tick_turned.len() > 20,
        "the waiting lanes were offered in the tick"
    );
}

#[test]
fn pr9b_replayed_while_a_declaration_waits_the_lanes_by_command_still_turn() {
    // pr9b 1939.09.02-05: the declaration waited for Army 1's general; 35 "declaring: nothing"
    // ticks held the sweep and no lane turned for four days at war
    let game = Game::new(true);
    let mut state = State::default();
    IN_PROCESS_ORDERS.with(|c| c.set(c.get() + 1));
    let mut plan = two_picks();
    plan["war"] = json!({"enabled": true});
    // the operation the memory names is in the plan (one the plan does not hold leaves no
    // executor state)
    plan["operations"] = json!([{"id": "0", "enemies": ["ENM"]}]);
    // an operation is prepared and its declaration is near (the remembered answer)
    state.done.insert("op:0:ready".into(), START - DAY);
    let ahead = AIR_DECLARE_AHEAD;
    state.done.insert(format!("declnear:at:{ahead}"), START);
    state.done.insert(format!("declnear:v:{ahead}"), 1);
    assert!(plan_operation::awaiting_war(&state));
    // the politics lane's last turn needed no input (its picks go by command)
    state.sched.lane_input.insert("politics", false);
    state.sched.lane_input.insert("fast:politics", false);
    tick(&mut state, &game, &plan, "l", START).unwrap();
    assert!(
        game.count("hoi4_politics_choose") >= 1,
        "the sweep turned a lane by command while the declaration waited"
    );
    // a tool that needed the input last time is deferred in that sweep (qq2: a slow mouse
    // order put the declaration a week late)
    let game = Game::new(false);
    let mut state2 = State::default();
    for (k, v) in &state.done {
        if k.starts_with("op:") || k.starts_with("declnear:") {
            state2.done.insert(k.clone(), *v);
        }
    }
    state2.sched.lane_input.insert("politics", false);
    state2.sched.lane_input.insert("fast:politics", false);
    note_tool_input("hoi4_politics_choose", true);
    tick(&mut state2, &game, &plan, "l", START).unwrap();
    assert_eq!(
        game.orders(),
        0,
        "no mouse order while the declaration is near"
    );
    // p10a 1939.08.31.15: the input sweep sent a 9.9 s mouse order in the last declaring tick and
    // the next tick came 27 game hours later; a waiting input lane takes no turn there
    let game = Game::new(false);
    let mut state4 = State::default();
    for (k, v) in &state.done {
        if k.starts_with("op:") || k.starts_with("declnear:") {
            state4.done.insert(k.clone(), *v);
        }
    }
    state4.sched.lane_input.insert("politics", true);
    state4.sched.lane_input.insert("fast:politics", true);
    state4.sched.turns.insert("politics", START - 5 * DAY);
    state4.war_active = true;
    tick(&mut state4, &game, &plan, "l", START).unwrap();
    assert_eq!(
        game.orders(),
        0,
        "no mouse order while the declaration is near"
    );
    // the plan can hold the sweep as before
    let game = Game::new(true);
    let mut state3 = State::default();
    for (k, v) in &state.done {
        if k.starts_with("op:") || k.starts_with("declnear:") {
            state3.done.insert(k.clone(), *v);
        }
    }
    state3.sched.lane_input.insert("politics", false);
    state3.sched.lane_input.insert("fast:politics", false);
    plan["scheduler"] = json!({"sweep_while_declaring": false});
    tick(&mut state3, &game, &plan, "l", START).unwrap();
    assert_eq!(game.count("hoi4_politics_choose"), 0);
}

#[test]
fn s1pol_replayed_a_never_turned_lane_has_its_first_turn_in_the_sweep_by_command_only() {
    // s1pol (28 war days): 17 of 31 starved lanes had never turned (occupation,
    // volunteers, diplomacy...), the fairness offering one every other tick at best
    IN_PROCESS_ORDERS.with(|c| c.set(c.get() + 1));
    let plan = two_picks();
    let quiet_but = |state: &mut State| {
        for (name, _) in lanes(&plan, false) {
            if name != "politics" {
                state.sched.lane_input.insert(name, false);
            }
        }
        state.sched.lane_input.insert("fast:politics", true);
        state.sched.begin_tick(START);
    };
    // the politics pick's tool is not known to go by command: deferred, the lane is an input lane
    // and keeps its wait for the fairness
    note_tool_input("hoi4_politics_choose", true);
    let game = Game::new(false);
    let mut state = State::default();
    quiet_but(&mut state);
    let mut lines = Vec::new();
    sweep(&mut state, &game, &plan, "l", START, &mut lines).unwrap();
    assert_eq!(game.orders(), 0, "no mouse order in the probe");
    assert_eq!(state.sched.lane_input.get("politics"), Some(&true));
    assert!(
        !state.sched.turns.contains_key("politics"),
        "its wait stands"
    );
    // known to go by command: the first turn sends it
    note_tool_input("hoi4_politics_choose", false);
    let game = Game::new(true);
    let mut state = State::default();
    quiet_but(&mut state);
    let mut lines = Vec::new();
    sweep(&mut state, &game, &plan, "l", START, &mut lines).unwrap();
    assert_eq!(game.count("hoi4_politics_choose"), 1, "{lines:?}");
    assert_eq!(state.sched.lane_input.get("politics"), Some(&false));
    // the plan can turn the probe off
    let game = Game::new(true);
    let mut state = State::default();
    quiet_but(&mut state);
    let mut plan = plan.clone();
    plan["scheduler"] = json!({"sweep_probe": false});
    let mut lines = Vec::new();
    sweep(&mut state, &game, &plan, "l", START, &mut lines).unwrap();
    assert_eq!(game.count("hoi4_politics_choose"), 0);
}

#[test]
fn s1pol_replayed_at_war_a_lane_past_the_fairness_promise_has_an_input_turn_in_a_long_tick() {
    // s1pol: war ticks of 4.8 s left no room under the 3 s yield; lanes stayed
    // silent 15-24 war days while the fairness served one every other tick
    let plan = two_picks();
    let ready = |state: &mut State, waited: GameHour, war: bool| {
        state.sched.begin_tick(START);
        for (name, _) in lanes(&plan, false) {
            state.sched.turns.insert(name, START - waited);
            state.sched.lane_input.insert(name, true);
        }
        state.war_active = war;
    };
    let long_tick = || Wall::now() - Duration::from_millis(4800);
    let run = |state: &mut State| {
        let game = Game::new(false);
        let mut lines = Vec::new();
        input_sweep(
            state,
            &game,
            &plan,
            "l",
            START,
            long_tick(),
            Duration::from_millis(2400),
            &mut lines,
        )
        .unwrap();
        game.orders()
    };
    let mut state = State::default();
    ready(&mut state, 4 * DAY, true);
    assert_eq!(run(&mut state), 1, "one input turn past the yield at war");
    // in peace the yield holds
    let mut state = State::default();
    ready(&mut state, 4 * DAY, false);
    assert_eq!(run(&mut state), 0);
    // a lane within the fairness's promise waits
    let mut state = State::default();
    ready(&mut state, 2 * DAY, true);
    assert_eq!(run(&mut state), 0);
    // the fairness served a lane in this tick: no floor
    let mut state = State::default();
    ready(&mut state, 4 * DAY, true);
    state.sched.fair_tick = Some((state.sched.tick_no, START));
    assert_eq!(run(&mut state), 0);
}

#[test]
fn c13n_replayed_the_war_floor_goes_to_the_starved_lane_not_to_a_lane_with_rows_due_for_a_day() {
    // c13n: the floor went to navy 18 times (rows due, a day's wait) while
    // production, politics and trade starved 15-47 days and no pass completed
    let plan = two_picks();
    let mut state = State::default();
    state.sched.begin_tick(START);
    for (name, _) in lanes(&plan, false) {
        state.sched.turns.insert(name, START - DAY / 2);
        state.sched.lane_input.insert(name, true);
    }
    state.sched.turns.insert("politics", START - 10 * DAY);
    state.sched.turns.insert("navy", START - 2 * DAY);
    assert!(lanes(&plan, false).iter().any(|(n, _)| *n == "navy"));
    state.sched.due.insert("navy", (START, 1));
    state.war_active = true;
    let game = Game::new(false);
    let mut lines = Vec::new();
    input_sweep(
        &mut state,
        &game,
        &plan,
        "l",
        START,
        Wall::now() - Duration::from_millis(4800),
        Duration::from_millis(2400),
        &mut lines,
    )
    .unwrap();
    assert_eq!(game.count("hoi4_politics_choose"), 1, "{lines:?}");
    assert!(!state.sched.tick_turned.contains("navy"));
}

#[test]
fn s2aw_replayed_a_lane_whose_row_falls_due_has_its_turn_first_and_one_with_nothing_due_costs_no_input(
) {
    // s2aw: the invasion lane had no turn from 1939.10.17 to 1940.04.04 though its
    // row's `when` held from 01.25; the navy lane one turn in the leg
    let plan = json!({"politics": [
        {"id": "a", "category": "government", "slot": 0, "idea": "idea_a",
         "when": "date >= 1849.6.1"}]});
    assert_eq!(lane_whens(&plan, "politics").len(), 1);
    assert_eq!(
        lane_whens(
            &json!({"invasions": [{"when": "x"}], "_w": [{"when": "y"}]}),
            "invasion"
        )
        .len(),
        1
    );
    assert_eq!(
        lane_whens(&json!({"decision_rules": [{"when": "x"}]}), "decisions").len(),
        1
    );
    assert!(lane_whens(&json!({"mio": [{"when": "x"}]}), "mio_lines").is_empty());
    let game = Game::new(false);
    let mut state = State::default();
    // an input lane, turned long ago
    state.sched.lane_input.insert("politics", true);
    state.sched.lane_input.insert("fast:politics", true);
    state.sched.turns.insert("politics", START - DAY);
    let early = START; // late April 1849: the row is not due
    state.sched.begin_tick(early);
    due_eval(&mut state, &game, &plan, early);
    assert_eq!(state.sched.due.get("politics").map(|d| d.1), Some(0));
    // nothing due: the input sweep gives it no input turn
    let mut lines = Vec::new();
    input_sweep(
        &mut state,
        &game,
        &plan,
        "l",
        early,
        Wall::now(),
        Duration::ZERO,
        &mut lines,
    )
    .unwrap();
    assert!(!state.sched.tick_turned.contains("politics"));
    // two months on the row has fallen due: the lane is served first
    let late = START + 60 * DAY;
    state.sched.begin_tick(late);
    due_eval(&mut state, &game, &plan, late);
    assert!(state.sched.due_fresh.contains_key("politics"));
    due_turn(&mut state, &game, &plan, "l", late).unwrap();
    assert_eq!(
        state.sched.turns.get("politics"),
        Some(&late),
        "its turn came first"
    );
    assert!(state.sched.due_fresh.is_empty(), "served");
}

#[test]
fn p10a_replayed_a_lane_quiet_on_its_input_turns_rests_and_the_lane_that_acted_goes_first() {
    // p10a: mio_traits was quiet on all four of its turns, each an input turn, while
    // production acted on every turn it had and waited 22 days in October
    assert_eq!(quiet_rest(0), 0);
    assert_eq!(quiet_rest(1), 0);
    assert_eq!(quiet_rest(2), 2 * FAIR_MAX_WAIT);
    assert_eq!(quiet_rest(3), 4 * FAIR_MAX_WAIT);
    assert_eq!(quiet_rest(9), QUIET_REST_MAX);
    let plan = two_picks();
    let mut state = State::default();
    state.sched.begin_tick(START);
    state.sched.lane_input.insert("politics", true);
    state.sched.quiet_in_row.insert("politics", 2);
    state.sched.turns.insert("politics", START - 4 * DAY);
    assert!(
        quiet_rests(&state, &plan, "politics", START),
        "6 days' rest after 2 quiet turns"
    );
    assert!(
        !quiet_rests(&state, &plan, "politics", START + 3 * DAY),
        "rested"
    );
    // a fallen-due row ends the rest; the plan can turn it off
    state.sched.due_fresh.insert("politics", START);
    assert!(!quiet_rests(&state, &plan, "politics", START));
    state.sched.due_fresh.clear();
    let mut off = plan.clone();
    off["scheduler"] = json!({"quiet_rest": false});
    assert!(!quiet_rests(&state, &off, "politics", START));
    // the input sweep passes the resting lane by
    let game = Game::new(false);
    let mut lines = Vec::new();
    input_sweep(
        &mut state,
        &game,
        &plan,
        "l",
        START,
        Wall::now(),
        Duration::ZERO,
        &mut lines,
    )
    .unwrap();
    assert!(!state.sched.tick_turned.contains("politics"));
    // a quiet input turn counts, an acting one clears the count
    let mut state = State::default();
    let opened = open_turn(&mut state, "politics", START);
    INPUT_CALLS.with(|c| c.set(c.get() + 1));
    close_turn(&mut state, "politics", opened, None);
    assert_eq!(state.sched.quiet_in_row.get("politics"), Some(&1));
    let opened = open_turn(&mut state, "politics", START);
    close_turn(&mut state, "politics", opened, Some("acted".into()));
    assert_eq!(state.sched.quiet_in_row.get("politics"), None);
}

/// The J2f leg's plan rows (W/c9/live/q/plans/leg-v3-19400401/plan.json): Denmark's and
/// Norway's dated declarations and op_weser_den.
fn j2f_plan() -> Value {
    let when = json!({"all": [{"all": ["date >= 1940.4.9", "capitulated:POL",
        "focus_completed:GER_operation_weserubung"]}]});
    json!({"war": {"enabled": true},
        "diplomacy": [
            {"id": "dip_declare_den", "action": "declare", "target": "DEN", "when": when},
            {"id": "dip_declare_nor", "action": "declare", "target": "NOR", "when": when},
            {"id": "dip_declare_hol", "action": "declare", "target": "HOL",
             "when": {"all": ["date >= 1940.5.10"]}}],
        "operations": [{"id": "op_weser_den", "enemies": ["DEN"], "execute_on": "at_war_with:DEN",
            "formations": [{"army": "Armee Dänemark", "role": "line"},
                           {"army": "Army 3", "role": "line"}]}]})
}

/// the record's plan memory at the end (plan_state.json: op_weser_den
/// prepared from 60796560, never ':ready'; the war goals on DEN and NOR marked at 60796624; no
/// declaration key, no 'declwait'): from 04.09 to 04.16 the tick's declaration block never
/// opened (awaiting_war false, declaration_overdue waiting for the 10-day window, 04.19). On the
/// declaration's day the block opens in the first tick, ahead of the obliged duties.
#[test]
fn j2f_replayed_the_declaration_block_opens_on_its_day_with_the_operation_unready() {
    let plan = j2f_plan();
    let mut state = State::default();
    for (k, v) in [
        ("op:op_weser_den:prep", 60796560),
        ("dipgoal:dip:id:dip_declare_den", 60796624),
        ("dipgoal:dip:id:dip_declare_nor", 60796624),
    ] {
        state.done.insert(k.into(), v);
    }
    let day = super::date_hour("1940.4.9").unwrap();
    // the day before: the block stays shut, the fence is the day
    let game = Game::new(false);
    game.hour.set(day - 9);
    let mut early = State {
        done: state.done.clone(),
        ..Default::default()
    };
    let _ = tick(&mut early, &game, &plan, "l", day - 9);
    assert!(!early.sched.tick_turned.contains("dated"));
    assert_eq!(early.sched.fence, Some(day));
    // 04.09.15 (the J2f clock after a 10-second tick at speed 2 from 04.08.13)
    let now = day + 15;
    let game = Game::new(false);
    game.hour.set(now);
    let _ = tick(&mut state, &game, &plan, "l", now);
    assert!(
        state.sched.tick_turned.contains("dated"),
        "the declaration block ran in the day's first tick, ahead of the obliged duties"
    );
    // HOL's day is the next fence
    assert_eq!(state.sched.fence, super::date_hour("1940.5.10"));
}

/// R-q15, J2l (plan_state.json and native.stderr [ops]): op_weser_den prepared from
/// 60796560, never ':ready' nor ':primed' (its line 'does not draw for Army Group 3 in peace'),
/// its note 'prepared, waits for execute_on' from 04.01 to 04.21; execute_on at_war_with:DEN.
/// It held DEN's declaration its full 10 days (04.09 to 04.21.11, 'waited its bound (at most 10
/// days)'). Waiting only for the war its own declaration starts, it holds no declaration on DEN;
/// an operation still at its orders (another note) holds as before.
#[test]
fn r_q15_an_operation_waiting_only_for_the_declarations_war_does_not_hold_it() {
    let plan = j2f_plan();
    let mut state = State::default();
    state.done.insert("op:op_weser_den:prep".into(), 60796560);
    state
        .done
        .insert("op:op_weser_den:awaitwar".into(), 60796612);
    assert_eq!(super::plan_operation::unready(&state, &plan, "DEN"), None);
    // still preparing (J2k's 04.01 burst: an order since clears the mark): it holds
    state.done.remove("op:op_weser_den:awaitwar");
    assert_eq!(
        super::plan_operation::unready(&state, &plan, "DEN").as_deref(),
        Some("op_weser_den")
    );
    // waiting for another war's trigger: it holds this declaration
    let mut other = plan.clone();
    other["operations"][0]["execute_on"] = json!("at_war_with:NOR");
    state
        .done
        .insert("op:op_weser_den:awaitwar".into(), 60796612);
    assert_eq!(
        super::plan_operation::unready(&state, &other, "DEN").as_deref(),
        Some("op_weser_den")
    );
}

/// R-q16, J2m (plan_state.json at 60797705 and native.stderr [ops] of 05.10-05.18):
/// op_lowlands ready since 60796586, op_france started (prep 60796560), never ready, its note
/// 'front of Army Group 4 near state 29: false no_border' (state 29 held by FRA touches no state
/// GER controls: only the Low Countries' war gives it a border). HOL, BEL and LUX were held on
/// it from 05.10.06 (declwait 60797501) to the leg's end. A hold only a war lifts holds no
/// declaration: on 05.10 and 05.11 no operation holds any of the three.
#[test]
fn r_q16_an_operation_held_by_a_refusal_only_the_war_lifts_holds_no_declaration() {
    let plan = json!({"operations": [
        {"id": "op_lowlands", "enemies": ["BEL", "HOL", "LUX"], "execute_on": "at_war_with:HOL",
         "planning_gate": true, "formations": [{"army": "Armee Pommern", "role": "line"}]},
        {"id": "op_france", "enemies": ["FRA", "LUX", "BEL", "HOL"],
         "execute_on": "at_war_with:HOL", "planning_gate": true,
         "formations": [{"army": "Panzergruppe Ost", "role": "mobile"}]}]});
    let mut state = State::default();
    for (k, v) in [
        ("op:op_lowlands:prep", 60796560),
        ("op:op_lowlands:primed", 60796586),
        ("op:op_lowlands:ready", 60796586),
        ("op:op_france:prep", 60796560),
    ] {
        state.done.insert(k.into(), v);
    }
    // op_france's front of Army Group 4 near state 29 refused no_border (war_only_step)
    assert!(super::plan_operation::war_only_step(
        "hoi4_army_front",
        &json!({"army": "Army Group 4", "state_id": 29}),
        "no_border"
    ));
    state.done.insert("op:op_france:warstep".into(), 60797501);
    for day in ["1940.5.10", "1940.5.11"] {
        state.last_hour = super::date_hour(day).unwrap() + 6;
        for tag in ["HOL", "BEL", "LUX"] {
            assert_eq!(
                super::plan_operation::unready(&state, &plan, tag),
                None,
                "{tag} on {day}"
            );
        }
    }
    // a peace step since (J2n: 'assemble Army 8: true Verified') clears the mark: it holds
    state.done.remove("op:op_france:warstep");
    assert_eq!(
        super::plan_operation::unready(&state, &plan, "HOL").as_deref(),
        Some("op_france")
    );
}

/// J2n (native.stderr [step] 1542): the tick that began 04.08.14 (60796741) sent
/// hoi4_mio_trait twice, the run's first calls of it, 48.5 s together; at speed 2 the game ran
/// to about 04.13, and DEN and NOR were declared back to back (6.7 s apart, request ids
/// plan-dp-...-19 and -20) in the next tick, plan 04.09. An order never timed in this run waits
/// within two game days of a dated declaration; the war's own orders do not.
#[test]
fn j2n_an_order_of_unknown_length_waits_on_the_eve_of_the_date() {
    let day = super::date_hour("1940.4.9").unwrap();
    let game = Game::new(false);
    game.hour.set(day - 10);
    let mut state = State::default();
    state.sched.fence = Some(day);
    let (ok, why) = state
        .act(
            &game,
            "l",
            "hoi4_mio_trait",
            json!({"mio": "GER_mauser_organization", "trait": "t"}),
            "t",
        )
        .unwrap();
    assert!(
        !ok && why.starts_with("deferred: hoi4_mio_trait has no measured length"),
        "{why}"
    );
    let (ok, why) = state
        .act(
            &game,
            "l",
            "hoi4_army_plan",
            json!({"army": "Army 3", "execute": true}),
            "t",
        )
        .unwrap();
    assert!(ok, "the declaration's burst goes: {why}");
}

/// the tick of 04.03.10 ran 46 s at speed 3 and passed Denmark's day near
/// its 30th second; its rename (946021.4) went at about 04.10.15. Once the clock has reached
/// the tick's fence an order is deferred; the declaration itself and an event answer are not.
#[test]
fn j2f_an_order_after_the_declarations_day_came_waits_for_the_next_tick() {
    let day = super::date_hour("1940.4.9").unwrap();
    let game = Game::new(false);
    game.hour.set(day - 2);
    let mut state = State::default();
    state.sched.fence = Some(day);
    note_tool_secs("hoi4_army_rename", 0.5);
    let (ok, why) = state
        .act(
            &game,
            "l",
            "hoi4_army_rename",
            json!({"army": "Army 9", "name": "Panzergruppe Süd"}),
            "t",
        )
        .unwrap();
    assert!(ok, "before the day: sent ({why})");
    game.hour.set(day + 15);
    let (ok, why) = state
        .act(
            &game,
            "l",
            "hoi4_air_wing_create",
            json!({"state_id": 66}),
            "t",
        )
        .unwrap();
    assert!(
        !ok && why.starts_with("deferred: the day of a dated declaration (1940.4.9)"),
        "{why}"
    );
    let (ok, why) = state
        .act(
            &game,
            "l",
            "hoi4_diplomacy_act",
            json!({"action": "declare_war", "country": "DEN", "confirm": "declare_war"}),
            "t",
        )
        .unwrap();
    assert!(ok, "{why}");
    assert!(state.failures.is_empty(), "a deferral is no failure");
}

/// J2f (native.stderr [order]): the obliged tick of 04.16 sent hoi4_air_wing_create
/// (11.1 s) and hoi4_mio_trait (4.3 s, then 44.0 s: 'stage organisation detail (timed out) x4
/// 12074'). At speed 3 (spdw:dayms:3 5446) 44 s is 194 game hours: with a dated declaration 2
/// days ahead it waits; a 4-second order (18 game hours) waits too, a click (0.5 s) goes.
#[test]
fn j2f_an_order_slower_than_the_time_to_the_date_waits_for_the_date() {
    let day = super::date_hour("1940.4.9").unwrap();
    let game = Game::new(false);
    let mut state = State::default();
    state.done.insert("spdw:dayms:3".into(), 5446);
    state.done.insert("spdw:read_speed".into(), 3);
    state.sched.fence = Some(day);
    note_tool_secs("hoi4_mio_trait", 43.952);
    note_tool_secs("hoi4_politics_choose", 0.5);
    // far from the date the slow order goes (the game's clock only moves forward)
    game.hour.set(day - 20 * DAY);
    let (ok, why) = state
        .act(
            &game,
            "l",
            "hoi4_mio_trait",
            json!({"mio": "x", "trait": "y"}),
            "t",
        )
        .unwrap();
    assert!(ok, "{why}");
    note_tool_secs("hoi4_mio_trait", 43.952);
    game.hour.set(day - 48);
    let (ok, why) = state
        .act(
            &game,
            "l",
            "hoi4_mio_trait",
            json!({"mio": "x", "trait": "y"}),
            "t",
        )
        .unwrap();
    assert!(
        !ok && why.contains("took 44 s last time, 194 game hours at speed 3"),
        "{why}"
    );
    let (ok, why) = state
        .act(
            &game,
            "l",
            "hoi4_politics_choose",
            json!({"idea": "a"}),
            "t",
        )
        .unwrap();
    assert!(ok, "{why}");
}

/// J2g's tick across 04.09 (native.stderr [step] ending 1796948392, 54.9 s, 04.06.05 to
/// 04.10.13 at speed 2, 11.7 wall s a game day): its reads with their recorded seconds.
fn j2g_tick_reads() -> Vec<(&'static str, f64)> {
    let mut calls = Vec::new();
    for i in 0..72 {
        calls.push(("hoi4_states", 12.061 / 72.0));
        if i % 3 == 0 && calls.iter().filter(|c| c.0 == "hoi4_supply").count() < 21 {
            calls.push(("hoi4_supply", 7.332 / 21.0));
        }
        if i % 24 == 0 {
            calls.push(("hoi4_air_region_probe", 13.116 / 3.0));
            calls.push(("hoi4_focus_available", 5.167 / 3.0));
        }
    }
    calls
}

/// The record's reads replayed against a clock that runs at J2g's pace while they take their
/// seconds.
struct J2gClock {
    hour: Cell<f64>,
}
impl Tools for J2gClock {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        if args.get("request_id").is_some() {
            return Ok(json!({"receipt": {"status": "Verified"}}));
        }
        if name == "hoi4_overview" {
            return Ok(json!({"date": {"raw": self.hour.get() as GameHour}}));
        }
        let secs = j2g_tick_reads()
            .iter()
            .find(|(n, _)| *n == name)
            .map_or(0.0, |(_, s)| *s);
        self.hour.set(self.hour.get() + secs * 24.0 / 11.7);
        Ok(json!({}))
    }
}

/// THE TICK IS THE UNIT: replaying J2g's reads tick after tick from
/// 04.06.05, each tick ends at its budget (one game day, or Denmark's day), so a tick begins
/// on 04.09 within one call's span (the longest, a 4.4 s air region probe, 9 game hours), where
/// J2g's one tick ran on to 04.10.13; a tick that reached its budget defers its orders.
#[test]
fn j2g_replayed_a_tick_ends_at_its_budget_and_the_declarations_day_begins_a_tick() {
    let day = super::date_hour("1940.4.9").unwrap();
    let start = super::date_hour("1940.4.6").unwrap() + 5;
    let game = J2gClock {
        hour: Cell::new(start as f64),
    };
    let mut begins = Vec::new();
    let mut now = start;
    while now < day {
        begins.push(now);
        let reads = TickReads {
            inner: &game,
            seen: Default::default(),
            forgotten: Default::default(),
            dirty: Default::default(),
            made: Default::default(),
            stop_at: Some(tick_stop_at(Some(day), now, DAY)),
            clock_at: Default::default(),
            picture: None,
            stale_at: Default::default(),
        };
        TICK_CUT.with(|c| c.set(false));
        let mut cut = false;
        for (i, (name, _)) in j2g_tick_reads().iter().enumerate() {
            // distinct keys: the record's reads are not shared
            if reads.call(name, &json!({"n": i})).is_err() {
                cut = true;
                break;
            }
        }
        assert!(cut, "the J2g tick is longer than its budget");
        // a cut tick defers its orders
        let mut state = State::default();
        let (ok, why) = state
            .act(
                &game,
                "l",
                "hoi4_army_detach",
                json!({"army": "Armee Süd"}),
                "t",
            )
            .unwrap();
        assert!(
            !ok && why.starts_with("deferred: the tick reached its budget"),
            "{why}"
        );
        TICK_CUT.with(|c| c.set(false));
        now = game.hour.get() as GameHour;
        assert!(
            now - begins.last().unwrap() <= DAY + 9,
            "one tick ran past its budget"
        );
    }
    assert!(
        now >= day && now <= day + 9,
        "a tick begins on Denmark's day: {}",
        now - day
    );
    assert!(begins.len() >= 3);
}

/// J2g2 (feed): 'the declaration waits for the attack to execute (operation
/// op_lowlands ...)' at 05.11.21, 05.14.15, 05.15.12 and 05.16.12; each tick a day after the last
/// pass began a new one, so PRE_HOLD never ran out. The first pass of 05.11.21 is kept: by
/// 05.14.15 the hold is over and the declaration goes. Denmark's pass of 04.17 does not count.
#[test]
fn j2g2_the_first_pass_before_a_declaration_is_kept_so_the_hold_ends() {
    let first = super::date_hour("1940.5.11").unwrap() + 21;
    let later = super::date_hour("1940.5.14").unwrap() + 15;
    assert_eq!(first_pass(Some(first), later), first);
    assert!(later - first_pass(Some(first), later) > plan_operation::PRE_HOLD);
    let denmark = super::date_hour("1940.4.17").unwrap() + 10;
    assert_eq!(first_pass(Some(denmark), first), first);
    assert_eq!(first_pass(None, first), first);
}

/// J2h (native.stderr [step]): ten ticks 'ended at its budget', nine of them
/// 'war carried to the next tick', from 04.03 to 04.21; Denmark went 04.10.14, Norway (same
/// day, its own operation) never. The dated block is exempt from the cut while it runs.
#[test]
fn j2h_the_dated_block_is_not_cut_by_the_tick_budget() {
    let day = super::date_hour("1940.4.10").unwrap() + 14;
    let game = J2gClock {
        hour: Cell::new((day + 30) as f64),
    };
    let reads = TickReads {
        inner: &game,
        seen: Default::default(),
        forgotten: Default::default(),
        dirty: Default::default(),
        made: Default::default(),
        stop_at: Some(day + 24),
        clock_at: Default::default(),
        picture: None,
        stale_at: Default::default(),
    };
    TICK_CUT.with(|c| c.set(false));
    TICK_EXEMPT.with(|c| c.set(true));
    assert!(reads.call("hoi4_states", &json!({})).is_ok());
    let mut state = State::default();
    let (ok, why) = state
        .act(&game, "l", "hoi4_army_detach", json!({"army": "x"}), "t")
        .unwrap();
    assert!(ok, "{why}");
    TICK_EXEMPT.with(|c| c.set(false));
    assert!(
        reads.call("hoi4_supply", &json!({})).is_err(),
        "outside the block it is cut"
    );
    TICK_CUT.with(|c| c.set(false));
}

/// R-q13 (plan_state.json): HOL, BEL and LUX's first pass was 05.10; on 05.17
/// (preexec0 60797673) a new one began and the declaration waited again 'for the attack to
/// execute'. The pass for the same declarations keeps its first hour.
#[test]
fn r_q13_the_same_declarations_keep_their_first_pass() {
    let first = super::date_hour("1940.5.10").unwrap() + 6;
    let later = 60797673;
    assert_eq!(
        same_declarations_first_pass(Some(first), true, later),
        first
    );
    assert_eq!(
        same_declarations_first_pass(Some(first), false, later),
        later
    );
}

/// R-q12 (J2k): 'mio ... trait ...: false skipped: held: refused (tick_budget: the tick reached
/// its budget (1940.4.21))': an order through a cut tick's reads is deferred by `State::act`,
/// never answered tick_budget (which the ledger took for the game's refusal).
#[test]
fn r_q12_an_order_is_never_answered_tick_budget() {
    let game = J2gClock {
        hour: Cell::new(100.0),
    };
    let reads = TickReads {
        inner: &game,
        seen: Default::default(),
        forgotten: Default::default(),
        dirty: Default::default(),
        made: Default::default(),
        stop_at: Some(10),
        clock_at: Default::default(),
        picture: None,
        stale_at: Default::default(),
    };
    TICK_CUT.with(|c| c.set(false));
    assert!(reads.call("hoi4_states", &json!({})).is_err());
    assert!(reads
        .call("hoi4_mio_trait", &json!({"request_id": "r1"}))
        .is_ok());
    let mut state = State::default();
    let (ok, why) = state
        .act(&reads, "l", "hoi4_mio_trait", json!({"trait": "x"}), "t")
        .unwrap();
    assert!(
        !ok && why.starts_with("deferred: the tick reached its budget"),
        "{why}"
    );
    assert!(state.failures.is_empty());
    TICK_CUT.with(|c| c.set(false));
}

/// J2o (plan_state.json at its end): wbran:roles 60797707, every other war-block
/// step 60796560 (pass_starved for all of them from 04.03.19): the budget cut the block in
/// `roles` every day and each turn began at `roles` again. A cut step is where the next turn
/// starts; the steps before it follow; a turn the budget did not cut starts at the top again.
/// Function-level.
#[test]
fn j2o_the_war_block_resumes_at_the_step_the_budget_cut() {
    let n = WAR_BLOCK_STEPS.len();
    let mut state = State::default();
    assert_eq!(war_block_start(&mut state, n), 0);
    // J2o: cut in `roles` (0): the next turn starts at `operations`, `roles` goes last
    state.done.insert(WAR_BLOCK_CUT.into(), 0);
    let start = war_block_start(&mut state, n);
    assert_eq!(WAR_BLOCK_STEPS[start], "operations");
    let mut order: Vec<usize> = (0..n).collect();
    order.rotate_left(start);
    assert_eq!(WAR_BLOCK_STEPS[*order.last().unwrap()], "roles");
    // taken once: a turn that was not cut starts at the top
    assert_eq!(war_block_start(&mut state, n), 0);
    // cut in the last step: the next turn starts at the top
    state.done.insert(WAR_BLOCK_CUT.into(), (n - 1) as i64);
    assert_eq!(war_block_start(&mut state, n), 0);
}

/// J2o (plan_state.json): layoutopen:Panzergruppe Süd from 04.01 to the end, the
/// role never formed, and the roles step ran the whole layout in every turn while the budget
/// ended the tick in it (wbran:roles to 60797707, every later step 60796560). A pass that
/// ordered nothing is not run again while the membership reads the same, for at most a game day;
/// a membership change or a day re-derives it. Function-level.
#[test]
fn j2o_the_roles_step_costs_what_changed() {
    struct Roster(std::cell::RefCell<i64>);
    impl Tools for Roster {
        fn call(&self, name: &str, _: &Value) -> Result<Value> {
            assert_eq!(name, "hoi4_armies");
            Ok(json!({"armies": [
                {"army": "Panzergruppe Ost", "division_count": *self.0.borrow(), "army_group": "Army Group 1"},
                {"army": "Armee Süd", "division_count": 16, "army_group": "Army Group 2"}]}))
        }
    }
    let tools = Roster(std::cell::RefCell::new(24));
    let now = 60796584;
    let mut state = State::default();
    let fp = membership_print(&tools);
    assert!(!roles_quiet(&state, fp, now), "no quiet pass yet: it runs");
    // the pass ordered nothing
    state.done.insert(ROLES_PRINT.into(), fp.unwrap());
    state.done.insert(ROLES_QUIET.into(), now);
    assert!(roles_quiet(&state, membership_print(&tools), now + 12));
    // three Panzer-Divisionen move: the membership changed, it runs
    *tools.0.borrow_mut() = 21;
    assert!(!roles_quiet(&state, membership_print(&tools), now + 13));
    // the same membership a game day later: it runs
    *tools.0.borrow_mut() = 24;
    assert!(!roles_quiet(&state, membership_print(&tools), now + DAY));
}

/// layoutopen:Panzergruppe Süd stood the whole leg; only op_sov
/// names the role (prepare_from capitulated:FRA and date >= 1941.3.1), its layout `when`
/// (state_fully_controlled:10) held from 04.01 1940. A role counts as open only for an operation
/// that is due (started, or its prepare_from or execute_on holds). Function-level.
#[test]
fn j2o_a_role_of_a_far_operation_is_no_open_role() {
    struct NoReads;
    impl Tools for NoReads {
        fn call(&self, name: &str, _: &Value) -> Result<Value> {
            Err(Error::new("unexpected", name.to_string()))
        }
    }
    let plan = json!({
        "army_layout": [
            {"name_hint": "Panzergruppe Süd", "templates": ["Pz"], "when": "date >= 1939.1.1"},
            {"name_hint": "Armee Rhein", "templates": ["Inf"], "when": "date >= 1939.1.1"}
        ],
        "operations": [
            {"id": "op_sov", "prepare_from": "date >= 1941.3.1",
             "formations": [{"army": "Panzergruppe Süd"}]},
            {"id": "op_france", "prepare_from": "date >= 1939.10.1",
             "formations": [{"army": "Armee Rhein"}]}
        ]
    });
    let now = super::date_hour("1940.4.1").unwrap();
    let mut state = State::default();
    assert!(owner_roles_missing(&mut state, &NoReads, &plan, now));
    assert!(state.done.contains_key("layoutopen:Armee Rhein"));
    assert!(!state.done.contains_key("layoutopen:Panzergruppe Süd"));
    // a day after op_sov's date its role is open
    let later = super::date_hour("1941.3.2").unwrap();
    state.layout.insert("Armee Rhein".into(), "Army 3".into());
    assert!(owner_roles_missing(&mut state, &NoReads, &plan, later));
    assert!(state.done.contains_key("layoutopen:Panzergruppe Süd"));
    // started operations count whatever their trigger reads
    let mut state = State::default();
    state.layout.insert("Armee Rhein".into(), "Army 3".into());
    state.done.insert("op:op_sov:prep".into(), now);
    assert!(owner_roles_missing(&mut state, &NoReads, &plan, now));
}

/// The core's picture of the hour as the core publishes it: armies and wars sections, the open
/// events as a lane's extra read.
fn publish_picture(run: &str, hour: GameHour) {
    use crate::exec_core::{Picture, Section};
    let mut pic = Picture {
        hour,
        ..Default::default()
    };
    let section = |body: Value| Section {
        counter: 1,
        body: std::sync::Arc::new(body),
        hour,
        error: None,
    };
    pic.sections.insert(
        "armies".into(),
        section(json!({"armies": [{"army": "from the picture"}]})),
    );
    pic.sections.insert(
        "wars".into(),
        section(json!({"wars": [], "from": "picture"})),
    );
    // a section the read failed: never served
    pic.sections.insert(
        "battles".into(),
        Section {
            error: Some("torn_read".into()),
            ..section(Value::Null)
        },
    );
    pic.extra.insert(
        crate::exec_core::extra_key("hoi4_events", &json!({})),
        std::sync::Arc::new(json!({"open": [], "from": "picture"})),
    );
    crate::exec_core::publish(run, &pic);
}

fn tick_reads<'a>(game: &'a Game, picture: Option<&str>) -> TickReads<'a> {
    TickReads {
        inner: game,
        seen: Default::default(),
        forgotten: Default::default(),
        dirty: Default::default(),
        made: Default::default(),
        stop_at: None,
        clock_at: Default::default(),
        picture: picture.map(str::to_string),
        stale_at: Default::default(),
    }
}

#[test]
fn the_tick_takes_every_section_the_core_read_this_hour_from_its_picture() {
    // campaign 1939.08-1940.07 (7a4fc8a7): the old tick's 70 runs made 6,895 reads from the game
    // (17 s of wall a run, a run every 4-5 game days at war); fleets, air, the country, the
    // stockpile, the commanders, the alerts and research were read by the core in the same hour
    let run = "tick-reads-sections-test";
    use crate::exec_core::{Picture, Section};
    let mut pic = Picture {
        hour: START,
        ..Default::default()
    };
    let section = |body: Value| Section {
        counter: 1,
        body: std::sync::Arc::new(body),
        hour: START,
        error: None,
    };
    for name in [
        "fleets",
        "air",
        "country",
        "stockpile",
        "commanders",
        "alerts",
        "research",
        "supply",
    ] {
        pic.sections.insert(
            name.into(),
            section(json!({"from": "picture", "section": name})),
        );
    }
    crate::exec_core::publish(run, &pic);
    TICK_HOUR.with(|c| c.set(Some(START + 1)));
    let game = Game::new(true);
    let reads = tick_reads(&game, Some(run));
    for (tool, args) in [
        ("hoi4_fleets", json!({})),
        ("hoi4_air", json!({})),
        ("hoi4_country_status", json!({})),
        ("hoi4_stockpile", json!({})),
        ("hoi4_commanders", json!({})),
        ("hoi4_alerts", json!({})),
        ("hoi4_research", json!({})),
        ("hoi4_supply", json!({"summary": true})),
    ] {
        assert_eq!(
            reads.call(tool, &args).unwrap()["from"],
            "picture",
            "{tool}"
        );
    }
    assert_eq!(game.calls.borrow().len(), 0, "{:?}", game.calls.borrow());
    // other arguments are another read: from the game
    reads
        .call("hoi4_supply", &json!({"summary": false}))
        .unwrap();
    assert_eq!(game.count("hoi4_supply"), 1);
    // the tick's own fleet order: the fleets of a picture built before it come from the game
    let game = Game::new(true);
    let reads = tick_reads(&game, Some(run));
    reads
        .call("hoi4_fleet_mission", &json!({"request_id": "f"}))
        .unwrap();
    reads.call("hoi4_fleets", &json!({})).unwrap();
    assert_eq!(
        game.count("hoi4_fleets"),
        1,
        "the picture predates the fleet order"
    );
    // the run's cost names its reads by class
    let cost = tick_cost();
    assert!(
        cost["reads"]["calls"].is_u64() && cost["input"]["ms"].is_f64(),
        "{cost}"
    );
}

#[test]
fn the_tick_reads_armies_wars_and_events_from_the_cores_picture_of_the_hour() {
    // q67 war bed: the core read armies and wars every game hour in its picture and
    // the old tick read them again from the game (about 935 armies and 400 wars reads, 43 s of a
    // 277 s bed); the open events the core's lanes read too
    let run = "tick-reads-picture-test";
    publish_picture(run, START);
    TICK_HOUR.with(|c| c.set(Some(START + 2)));
    let game = Game::new(true);
    let reads = tick_reads(&game, Some(run));
    let before = tick_read_counts()["from_picture"].as_u64().unwrap();
    let armies = reads
        .call("hoi4_armies", &json!({"threat": false}))
        .unwrap();
    assert_eq!(armies["armies"][0]["army"], "from the picture");
    assert_eq!(
        reads.call("hoi4_wars", &json!({})).unwrap()["from"],
        "picture"
    );
    assert_eq!(
        reads.call("hoi4_events", &json!({})).unwrap()["from"],
        "picture"
    );
    assert_eq!(game.calls.borrow().len(), 0, "{:?}", game.calls.borrow());
    assert_eq!(
        tick_read_counts()["from_picture"].as_u64().unwrap(),
        before + 3
    );
    // other arguments are another read (threat), a read the picture lacks comes from the game
    reads.call("hoi4_armies", &json!({})).unwrap();
    reads.call("hoi4_decisions_state", &json!({})).unwrap();
    reads.call("hoi4_battles", &json!({"limit": 40})).unwrap();
    assert_eq!(game.count("hoi4_armies"), 1);
    assert_eq!(game.count("hoi4_decisions_state"), 1);
    assert_eq!(game.count("hoi4_battles"), 1);

    // the tick's own order that may move them: a picture built before it answers nothing; the
    // next picture does
    let game = Game::new(true);
    let reads = tick_reads(&game, Some(run));
    reads
        .call("hoi4_decision_take", &json!({"request_id": "d"}))
        .unwrap();
    reads.call("hoi4_wars", &json!({})).unwrap();
    assert_eq!(game.count("hoi4_wars"), 1, "the picture predates the order");
    std::thread::sleep(std::time::Duration::from_millis(2));
    publish_picture(run, START + 2);
    let reads2 = tick_reads(&game, Some(run));
    *reads2.stale_at.borrow_mut() = reads.stale_at.borrow().clone();
    assert_eq!(
        reads2.call("hoi4_wars", &json!({})).unwrap()["from"],
        "picture"
    );
    assert_eq!(game.count("hoi4_wars"), 1);
    // an order that leaves them (research) keeps the picture
    let game = Game::new(true);
    let reads = tick_reads(&game, Some(run));
    reads
        .call("hoi4_research_start", &json!({"request_id": "r"}))
        .unwrap();
    reads
        .call("hoi4_armies", &json!({"threat": false}))
        .unwrap();
    assert_eq!(game.count("hoi4_armies"), 0);

    // a picture older than the hours the tick shares its own reads at, an unknown clock, or no
    // core: from the game
    TICK_HOUR.with(|c| c.set(Some(START + 2 + READ_SHARE_HOURS)));
    let game = Game::new(true);
    tick_reads(&game, Some(run))
        .call("hoi4_wars", &json!({}))
        .unwrap();
    TICK_HOUR.with(|c| c.set(None));
    tick_reads(&game, Some(run))
        .call("hoi4_wars", &json!({}))
        .unwrap();
    TICK_HOUR.with(|c| c.set(Some(START + 2)));
    tick_reads(&game, None)
        .call("hoi4_wars", &json!({}))
        .unwrap();
    tick_reads(&game, Some("another-run"))
        .call("hoi4_wars", &json!({}))
        .unwrap();
    assert_eq!(game.count("hoi4_wars"), 4);
    TICK_HOUR.with(|c| c.set(None));
}

/// Reads answer `{}`; every order is refused with `code` (None: Verified). Records every call.
struct Busy {
    calls: RefCell<Vec<(String, Value)>>,
    code: Cell<Option<&'static str>>,
}
impl Tools for Busy {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        self.calls
            .borrow_mut()
            .push((name.to_string(), args.clone()));
        if args.get("request_id").is_some() {
            return match self.code.get() {
                Some(code) => Err(Error::new(code, "the input is taken")),
                None => Ok(
                    json!({"receipt": {"status": "Verified"}, "in_process": {"backend": "inprocess"}}),
                ),
            };
        }
        Ok(json!({}))
    }
}

#[test]
fn a_due_dated_row_takes_the_first_lane_turn_and_a_blocked_turn_does_not_count() {
    // q67 war bed: the declaration due since 08.14 (latest 10.13) waited for the
    // diplomacy lane's rotation; its four turns before the war ended input_busy, read-back failed
    // or events_open and each counted as the lane's turn
    let plan = json!({"diplomacy": [
        {"id": "dip_later", "action": "call_to_arms", "target": "ZZC", "when": "date >= 1939.8.14", "expect": "1939.08.14"},
        {"id": "dip_undated", "action": "invite_to_faction", "target": "ZZD", "when": "date >= 1939.4.16"}]});
    let now = date_hour("1939.8.20").unwrap();
    let rows = lane_dated_rows(&plan, "diplomacy");
    assert_eq!(
        rows.len(),
        1,
        "only the row with a route date is dated: {rows:?}"
    );
    let declare = json!({"diplomacy": [{"id": "d", "action": "declare", "target": "ZZE", "when": "date >= 1940.5.10"}]});
    assert_eq!(
        lane_dated_rows(&declare, "diplomacy").len(),
        1,
        "a declaration is dated by a date in its condition"
    );
    assert_eq!(
        lane_dated_rows(
            &json!({"production": [{"id": "p", "when": "date >= 1939.4.16"}]}),
            "production"
        )
        .len(),
        0,
        "outside diplomacy only a route date dates a row"
    );
    assert_eq!(lane_dated_rows(&plan, "production").len(), 0);
    assert!(
        dated_urgency(0, Some(now - DAY), now) < dated_urgency(0, Some(now + DAY), now),
        "furthest past its latest first"
    );
    assert!(
        dated_urgency(now, Some(now + 30 * DAY), now) < dated_urgency(now - 30 * DAY, None, now),
        "a latest date before none"
    );

    let tools = Busy {
        calls: RefCell::new(Vec::new()),
        code: Cell::new(None),
    };
    let mut state = State::default();
    state.sched.turns.insert("diplomacy", now - 5 * DAY);
    let out = dated_turn(&mut state, &tools, &plan, "l", now).unwrap();
    assert!(
        state.sched.tick_turned.contains("diplomacy"),
        "the dated row's lane had the turn: {out:?}"
    );
    // whatever the turn did, it was reasoned once; quiet: not offered again this game day
    if out.is_none() {
        assert_eq!(state.sched.turns.get("diplomacy"), Some(&now));
        state.sched.tick_turned.clear();
        assert!(dated_turn(&mut state, &tools, &plan, "l", now + 1)
            .unwrap()
            .is_none());
        assert!(
            !state.sched.tick_turned.contains("diplomacy"),
            "a quiet dated row waits for the next game day"
        );
    }

    // a blocked turn: the lane's last turn goes back and the block is named
    let mut state = State::default();
    state.sched.turns.insert("diplomacy", now - 5 * DAY);
    state.sched.turns.insert("diplomacy", now);
    state.last_ok = Some(false);
    state.last_answer = json!({"code": "input_busy"});
    assert_eq!(
        turn_counted(&mut state, "diplomacy", Some(now - 5 * DAY), now).as_deref(),
        Some("input_busy")
    );
    assert_eq!(state.sched.turns.get("diplomacy"), Some(&(now - 5 * DAY)));
    let starved = lanes_without_turn(&state, now);
    assert!(
        starved
            .iter()
            .any(|l| l.starts_with("diplomacy (blocked: input_busy at 1939.8.20")),
        "{starved:?}"
    );
    // the game's own refusal is a turn
    state.last_answer = json!({"code": "invalid_target"});
    state.sched.turns.insert("diplomacy", now);
    assert_eq!(
        turn_counted(&mut state, "diplomacy", Some(now - 5 * DAY), now),
        None
    );
    assert_eq!(state.sched.turns.get("diplomacy"), Some(&now));
    assert!(!lanes_without_turn(&state, now)
        .iter()
        .any(|l| l.contains("blocked")));
    // an event covering the screen: no further lane is offered in this tick (the next tick
    // answers the events first)
    state.last_answer = json!({"code": "events_open"});
    turn_counted(&mut state, "diplomacy", Some(now - 5 * DAY), now);
    assert!(state.sched.events_blocked);
    state.sched.tick_turned.clear();
    assert!(dated_turn(&mut state, &tools, &plan, "l", now + DAY)
        .unwrap()
        .is_none());
    assert!(!state.sched.tick_turned.contains("diplomacy"));
    state.sched.begin_tick(now + DAY);
    assert!(!state.sched.events_blocked);
}

#[test]
fn under_the_hosted_core_the_ticks_army_orders_of_the_q68_bed_are_refused_and_never_sent() {
    // q68 war bed (R39W): the tick's own-soil and operation steps sent these orders
    // (tool, step tag) while the units lane held the group's front; the group's divisions on its
    // front fell from 48 to 0 and no province was taken
    let bed: [(&str, &str); 10] = [
        ("hoi4_army_move", "so"),
        ("hoi4_army_merge", "st"),
        ("hoi4_army_front", "of"),
        ("hoi4_army_offensive", "oo"),
        ("hoi4_army_plan", "ox"),
        ("hoi4_army_front", "of"),
        ("hoi4_army_offensive", "oo"),
        ("hoi4_army_plan", "ox"),
        ("hoi4_army_move", "so"),
        ("hoi4_army_detach", "obliged"),
    ];
    let game = Game::new(true);
    let mut state = State {
        war_active: true,
        ..Default::default()
    };
    UNITS_HOSTED_TEST.with(|c| c.set(true));
    for (tool, tag) in bed {
        let (ok, why) = state
            .act(
                &game,
                "l",
                tool,
                json!({"army": "Army 1", "states": [10]}),
                tag,
            )
            .unwrap();
        assert!(
            !ok && why.starts_with("tick_army_order_blocked"),
            "{tool} {tag}: {why}"
        );
    }
    assert_eq!(game.orders(), 0, "{:?}", game.calls.borrow());
    // a war exercise started by another tick step is the units lane's to refuse; the exercise lane (tags ex, xd)
    // owns exercises at war too (it starts only armies no front, plan or operation holds), and a stop always goes
    let (ok, why) = state
        .act(
            &game,
            "l",
            "hoi4_army_exercise",
            json!({"armies": ["Army 1"], "on": true}),
            "oo",
        )
        .unwrap();
    assert!(!ok && why.starts_with("tick_army_order_blocked"), "{why}");
    let (_, why) = state
        .act(
            &game,
            "l",
            "hoi4_army_exercise",
            json!({"armies": ["Army 1"], "on": true}),
            "ex",
        )
        .unwrap();
    assert!(!why.starts_with("tick_army_order_blocked"), "{why}");
    let (_, why) = state
        .act(
            &game,
            "l",
            "hoi4_army_exercise",
            json!({"armies": ["Army 1"], "on": false}),
            "oo",
        )
        .unwrap();
    assert!(!why.starts_with("tick_army_order_blocked"), "{why}");
    // a commander and a template stay the tick's
    let (ok, why) = state
        .act(
            &game,
            "l",
            "hoi4_army_commander",
            json!({"army": "Army 1", "commander": "x"}),
            "st",
        )
        .unwrap();
    assert!(!why.starts_with("tick_army_order_blocked"), "{ok} {why}");
    // without the hosted units lane the tick orders as before
    UNITS_HOSTED_TEST.with(|c| c.set(false));
    let (_, why) = state
        .act(
            &game,
            "l",
            "hoi4_army_move",
            json!({"army": "Army 2", "state": 10}),
            "so",
        )
        .unwrap();
    assert!(!why.starts_with("tick_army_order_blocked"), "{why}");
}

/// UNDER THE HOSTED CORE THE TICK'S SPEED WRITER SENDS NOTHING TO THE CLOCK, a pause included:
/// the core is the one writer (it undoes a pause our own order made and leaves anyone else's).
#[test]
fn under_the_hosted_core_the_ticks_speed_writer_sends_nothing() {
    let game = Game::new(true);
    let mut state = State::default();
    UNITS_HOSTED_TEST.with(|c| c.set(true));
    let out = super::plan_speed::step(&mut state, &game, &json!({}), "l", START).unwrap();
    UNITS_HOSTED_TEST.with(|c| c.set(false));
    assert!(out.is_none());
    assert!(game.calls.borrow().is_empty(), "{:?}", game.calls.borrow());
}

/// THE COMMAND ROUND: every lane of the tick is judged by command once a game hour; a lane whose
/// order needs the input sends nothing, is owed the input (named in the rows of lanes without a
/// turn) and stays open for the tick's input turns; the same hour does not judge it twice.
#[test]
fn the_command_round_judges_every_lane_once_an_hour_and_an_input_order_is_owed() {
    let game = Game::new(false);
    let mut state = State::default();
    let mut plan = two_picks();
    plan["executor"] = json!({"core": true});
    let mut lines = Vec::new();
    command_round(&mut state, &game, &plan, "l", START, &mut lines).unwrap();
    assert_eq!(
        game.count("hoi4_politics_choose"),
        0,
        "an order not known to go by command waits for the input"
    );
    let owed: Vec<&str> = state.sched.owed.keys().copied().collect();
    assert!(
        owed.iter().any(|k| k.contains("politics")),
        "politics owed the input: {owed:?}"
    );
    assert!(
        owed.iter().all(|k| !state.sched.tick_turned.contains(k)),
        "owed lanes stay open for the input turns"
    );
    let judged = state.sched.cmd_hour.len();
    assert!(judged > 20, "every lane of the tick judged: {judged}");
    let today = lane_turns_today(&state, START);
    assert!(
        today["turns"].as_object().is_some_and(|t| !t.is_empty()),
        "{today}"
    );
    assert!(
        today["owed_input"]
            .as_object()
            .is_some_and(|o| o.keys().any(|k| k.contains("politics"))),
        "{today}"
    );
    // the same game hour: nothing judged again
    let calls = game.calls.borrow().len();
    state.sched.begin_tick(START);
    command_round(&mut state, &game, &plan, "l", START, &mut lines).unwrap();
    assert_eq!(
        game.calls.borrow().len(),
        calls,
        "one command turn a lane a game hour"
    );
    // a day later a lane still owed is named with what waits
    let starved = lanes_without_turn(&state, START + DAY);
    assert!(
        starved
            .iter()
            .any(|l| l.contains("politics (owed the input since")),
        "{starved:?}"
    );
    // off by the plan
    let mut state = State::default();
    command_round(
        &mut state,
        &game,
        &json!({"scheduler": {"command_round": false}}),
        "l",
        START,
        &mut lines,
    )
    .unwrap();
    assert!(state.sched.cmd_hour.is_empty());
}

/// THE LANE OWED THE INPUT LONGEST HAS IT (Denmark/Norway 1940 war bed: the navy owed the input
/// from its third day to the end, 978 game hours and more, while the war's deferred mouse orders
/// held the input sweep and the due turn in every tick): past the fairness's promise the oldest
/// owed lane takes the tick's input turn, and while the war's orders wait at most every other tick.
#[test]
fn a_lane_owed_the_input_past_the_fairness_wait_takes_the_input_while_the_war_waits() {
    // the bed's navy: a task force on hold, the plan's war mission for it
    struct Navy(Game);
    impl Tools for Navy {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            let out = self.0.call(name, args)?;
            Ok(if name == "hoi4_fleets" {
                json!({"fleets": [{"fleet": "Kriegsmarine", "admiral": "Erich Raeder", "task_forces": [
                    {"task_force": "Hochseeflotte", "mission": {"name": "hold", "code": 0}, "strength": 1.0}]}]})
            } else {
                out
            })
        }
    }
    let game = Navy(Game::new(false));
    let mut state = State::default();
    let mut plan = json!({"navy": {"fleets": [{"fleet": "Kriegsmarine", "admiral": "Erich Raeder",
        "missions": [{"id": "m_war", "mission": "convoy_raiding"}]}]}});
    plan["executor"] = json!({"core": true});
    let mut lines = Vec::new();
    state.sched.begin_tick(START);
    command_round(&mut state, &game, &plan, "l", START, &mut lines).unwrap();
    assert!(
        state.sched.owed.contains_key("navy"),
        "{:?}",
        state.sched.owed.keys().collect::<Vec<_>>()
    );
    assert_eq!(game.0.count("hoi4_fleet_mission"), 0);
    // the war's mouse orders wait in every tick, as in the bed
    state.round.war_waits = true;
    // within the fairness's promise: no owed turn
    let soon = START + FAIR_MAX_WAIT;
    state.sched.begin_tick(soon);
    assert!(owed_turn(&mut state, &game, &plan, "l", soon)
        .unwrap()
        .is_none());
    assert_eq!(game.0.count("hoi4_fleet_mission"), 0);
    // past it: the owed lane has the input, and is no longer owed
    let late = START + FAIR_MAX_WAIT + DAY;
    state.sched.begin_tick(late);
    owed_turn(&mut state, &game, &plan, "l", late).unwrap();
    assert_eq!(
        game.0.count("hoi4_fleet_mission"),
        1,
        "{:?}",
        game.0.calls.borrow()
    );
    assert!(!state.sched.owed.contains_key("navy"));
    // the next tick belongs to the war; the one after may serve an owed lane again
    state
        .sched
        .owed
        .insert("navy", (START, "an order by the input".into()));
    state.sched.begin_tick(late + 1);
    assert!(owed_turn(&mut state, &game, &plan, "l", late + 1)
        .unwrap()
        .is_none());
    assert!(
        state.sched.owed.contains_key("navy"),
        "the war keeps every other tick"
    );
    state.sched.begin_tick(late + 2);
    owed_turn(&mut state, &game, &plan, "l", late + 2).unwrap();
    assert!(
        !state.sched.owed.contains_key("navy"),
        "served on the tick after the war's"
    );
    // a fast key is never picked here, and the oldest pass lane goes first
    let mut owed: HashMap<&'static str, (GameHour, String)> = HashMap::new();
    owed.insert("fast:focus", (START - 10 * DAY, String::new()));
    owed.insert("designs", (START - 2 * DAY, String::new()));
    owed.insert("navy", (START - 5 * DAY, String::new()));
    assert_eq!(pick_owed(&owed, START + 2 * DAY), Some("navy"));
    assert_eq!(
        pick_owed(&owed, START - 5 * DAY + FAIR_MAX_WAIT),
        None,
        "owed exactly the promise: not yet"
    );
    // the bed's day row of 1940.4.20 (hours owed): navy 978, mio 811, templates 336, airborne 141,
    // politics 39 (a panel read), fast:focus: the navy is served first, politics not yet owed long
    let day = START + 1000;
    let mut bed: HashMap<&'static str, (GameHour, String)> = HashMap::new();
    for (lane, hours) in [
        ("navy", 978),
        ("mio", 811),
        ("templates", 336),
        ("airborne", 141),
        ("politics", 39),
        ("fast:focus", 990),
    ] {
        bed.insert(lane, (day - hours, String::new()));
    }
    assert_eq!(pick_owed(&bed, day), Some("navy"));
    bed.remove("navy");
    assert_eq!(pick_owed(&bed, day), Some("mio"));
    for lane in ["mio", "templates", "airborne"] {
        bed.remove(lane);
    }
    assert_eq!(pick_owed(&bed, day), None, "39 hours is within the promise");
}

/// `owed_pick` over a bare owed list (no ticks, nothing due): the hours' promise alone.
fn pick_owed(
    owed: &HashMap<&'static str, (GameHour, String)>,
    now: GameHour,
) -> Option<&'static str> {
    let sched = Sched {
        owed: owed.clone(),
        ..Sched::default()
    };
    owed_pick(&sched, now)
}

/// LW-DENNOR 1940.03 (f5fd782b): the navy was owed the input from the war's first day while the
/// core's army moves took the input in every old-tick run; it waited behind designs,
/// intelligence and MIO lines owed as long, and its fleet rows never sailed. A lane whose plan
/// rows just fell due goes ahead of lanes owed longer, and past the bound in ticks (the number of
/// lanes owed) it has its turn although every tick's input went to another order.
#[test]
fn an_owed_lane_whose_rows_fell_due_has_the_input_within_the_bound_while_other_orders_take_every_tick(
) {
    struct Navy(Game);
    impl Tools for Navy {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            let out = self.0.call(name, args)?;
            Ok(if name == "hoi4_fleets" {
                json!({"fleets": [{"fleet": "Kriegsmarine", "admiral": "Erich Raeder", "task_forces": [
                    {"task_force": "Hochseeflotte", "mission": {"name": "hold", "code": 0}, "strength": 1.0}]}]})
            } else {
                out
            })
        }
    }
    let game = Navy(Game::new(false));
    let mut state = State::default();
    let mut plan = json!({"navy": {"fleets": [{"fleet": "Kriegsmarine", "admiral": "Erich Raeder",
        "missions": [{"id": "m_war", "mission": "convoy_raiding"}]}]}});
    plan["executor"] = json!({"core": true});
    let mut lines = Vec::new();
    state.sched.begin_tick(START);
    command_round(&mut state, &game, &plan, "l", START, &mut lines).unwrap();
    assert!(state.sched.owed.contains_key("navy"));
    // two lanes owed longer (the bed's designs and MIO lines), nothing due for them
    state
        .sched
        .owed
        .insert("designs", (START - 5 * DAY, "an order by the input".into()));
    state
        .sched
        .owed
        .insert("mio", (START - 5 * DAY, "an order by the input".into()));
    state.sched.owed_ticks.insert("designs", 0);
    state.sched.owed_ticks.insert("mio", 0);
    // the declaration turned the navy's rows true
    state.sched.due_fresh.insert("navy", START);
    state.sched.due.insert("navy", (START, 1));
    state.sched.begin_tick(START + 1);
    assert_eq!(
        owed_pick(&state.sched, START + 1),
        Some("navy"),
        "rows just due go ahead of the older owed lanes"
    );
    let bound = owed_bound(&state.sched);
    assert_eq!(bound, 3, "the bound is the number of lanes owed");
    // every tick's input goes to another order (the units lane posting): the navy is served by the
    // bound whatever takes the input, and sends its fleet order
    let mut served = None;
    for t in 1..=2 * bound + 1 {
        let now = START + t as GameHour;
        state.sched.begin_tick(now);
        if owed_gate(&state.sched, false)
            && owed_turn(&mut state, &game, &plan, "l", now)
                .unwrap()
                .is_some()
        {
            served = Some(t);
            break;
        }
    }
    let served = served.expect("the navy had its owed turn within the bound");
    assert!(
        served <= bound + 1,
        "served at tick {served}, bound {bound}"
    );
    assert_eq!(
        game.0.count("hoi4_fleet_mission"),
        1,
        "{:?}",
        game.0.calls.borrow()
    );
    assert!(!state.sched.owed.contains_key("navy"));
}

/// No owed lane starves: N lanes owed at once, every tick's input taken by other orders, the
/// owed turn served one a tick past the bound: each lane has its turn within 2N ticks.
#[test]
fn n_owed_lanes_each_have_the_input_within_twice_their_count_of_ticks() {
    for n in [1usize, 3, 8, 40] {
        let names: Vec<&'static str> = (0..n)
            .map(|i| &*Box::leak(format!("lane{i:02}").into_boxed_str()))
            .collect();
        let mut sched = Sched::default();
        sched.begin_tick(START);
        for (i, name) in names.iter().enumerate() {
            sched
                .owed
                .insert(name, (START - i as GameHour, String::new()));
            sched.owed_ticks.insert(name, sched.ticks);
        }
        let mut served: HashMap<&'static str, u64> = HashMap::new();
        for t in 1..=(3 * n as u64 + 2) {
            sched.begin_tick(START + t as GameHour);
            // hours stay inside the promise: only the bound in ticks can serve them
            if owed_gate(&sched, false) {
                if let Some(name) = owed_pick(&sched, START + 1) {
                    sched.owed.remove(name);
                    served.insert(name, t);
                }
            }
        }
        assert_eq!(served.len(), n, "all {n} served: {served:?}");
        assert!(
            served.values().all(|&t| t <= 2 * n as u64),
            "n {n}: {served:?}"
        );
    }
}

/// THE CADENCE'S TURNS (the class fix of the old tick's starvation, see `cadence_turn`): the first
/// turn is a full tick that keeps its merged plan and the events it saw and leaves the sweeps by
/// command to the slices; the turns after it in the same game day are slices under that plan,
/// each serving the lane waiting longest and judging lanes by command; the next game day's first
/// turn is full again. Each turn's row says which, why, and its inputs.
#[test]
fn the_cadence_runs_one_full_tick_a_game_day_and_slices_between() {
    let game = Game::new(false);
    let mut state = State::default();
    let mut plan = two_picks();
    plan["executor"] = json!({"core": true});
    cadence_turn(&mut state, &game, &plan, "l", START).unwrap();
    let row = std::mem::take(&mut state.sched.slice.row);
    assert_eq!(row["kind"], json!("full"), "{row}");
    assert_eq!(row["cause"], json!("no full run yet"));
    assert!(
        state.sched.slice.plan.is_some(),
        "the merged plan is kept for the slices"
    );
    assert!(
        state.sched.cmd_hour.is_empty(),
        "the full tick leaves the sweeps by command to the slices"
    );
    // a slice in the same game day: the lane waiting longest, then lanes by command
    cadence_turn(&mut state, &game, &plan, "l", START + 1).unwrap();
    let row = std::mem::take(&mut state.sched.slice.row);
    assert_eq!(row["kind"], json!("slice"), "{row}");
    assert_eq!(row["cause"], json!("the full run of this game day is done"));
    assert!(row["lane"].is_string(), "a slice serves a lane: {row}");
    assert_eq!(row["inputs"]["new_event"], json!(false), "{row}");
    let first = row["lane"].as_str().unwrap().to_string();
    cadence_turn(&mut state, &game, &plan, "l", START + 2).unwrap();
    let row = std::mem::take(&mut state.sched.slice.row);
    assert_eq!(row["kind"], json!("slice"));
    assert_ne!(
        row["lane"].as_str().unwrap(),
        first,
        "the next slice serves the next longest wait"
    );
    // the next game day begins with a full tick
    cadence_turn(&mut state, &game, &plan, "l", START + DAY).unwrap();
    assert_eq!(state.sched.slice.row["kind"], json!("full"));
    assert_eq!(
        state.sched.slice.row["cause"],
        json!("a game day since the last full run ended")
    );
    // a lane not reached under the slices is named with its cause
    let starved = lanes_without_turn(&state, START + 3 * DAY);
    assert!(
        starved.iter().all(|l| l.contains(" (")),
        "every lane without a turn has its cause: {starved:?}"
    );
}

/// THE CADENCE'S WAKES (SCHED1, campaign 7a4fc8a7: fuel at 1.0-1.2 for two weeks, the fuel and
/// trade lanes without a turn on 64 of 64 sampled days): fuel falling short of the operations'
/// need in the core's picture of the next hour wakes the fuel and trade lanes; the slices of that
/// hour serve them, each slice row saying what raised its lane (the facts come from the published
/// picture, `wake_facts`: no read of the game's).
#[test]
fn a_fuel_shortage_wakes_the_fuel_and_trade_lanes_within_the_hour() {
    use crate::exec_core::{Picture, Section};
    let run = "cadence-wakes-fuel-test";
    let publish = |hour: GameHour, fuel_days: f64| {
        let mut pic = Picture {
            hour,
            ..Default::default()
        };
        let section = |body: Value| Section {
            counter: 1,
            body: std::sync::Arc::new(body),
            hour,
            error: None,
        };
        pic.sections.insert(
            "country".into(),
            section(json!({"fields": {"fuel": {"value": fuel_days}}})),
        );
        crate::exec_core::publish(run, &pic);
    };
    CADENCE_PICTURE.with(|c| *c.borrow_mut() = Some(run.to_string()));
    let game = Game::new(false);
    let mut state = State::default();
    let mut plan = two_picks();
    plan["executor"] = json!({"core": true});
    publish(START, 400.0);
    cadence_turn(&mut state, &game, &plan, "l", START).unwrap();
    assert_eq!(
        std::mem::take(&mut state.sched.slice.row)["kind"],
        json!("full")
    );
    assert!(state.sched.slice.woken.is_empty());
    let fuel_timer = state.bad.get("mfuel:x").copied();
    // the next hour's picture: fuel for 5 days against an operation's 60
    publish(START + 1, 5.0);
    cadence_turn(&mut state, &game, &plan, "l", START + 1).unwrap();
    let row = std::mem::take(&mut state.sched.slice.row);
    assert_eq!(row["kind"], json!("slice"), "{row}");
    let woke = row["inputs"]["woke"].to_string();
    assert!(
        woke.contains("\"fuel\"")
            && woke.contains("\"fast:trade\"")
            && woke.contains("fuel fell short"),
        "{row}"
    );
    // the slices of the hour serve the woken lanes, each row saying why
    let mut served: Vec<(String, Value)> =
        vec![(text(&row["lane"]).to_string(), row["lane_why"].clone())];
    for _ in 0..80 {
        if !["fuel", "fast:trade"]
            .iter()
            .any(|l| state.sched.slice.woken.contains_key(*l))
        {
            break;
        }
        cadence_turn(&mut state, &game, &plan, "l", START + 1).unwrap();
        let row = std::mem::take(&mut state.sched.slice.row);
        served.push((text(&row["lane"]).to_string(), row["lane_why"].clone()));
    }
    CADENCE_PICTURE.with(|c| *c.borrow_mut() = None);
    // each woken lane the slices own turns within the hour (served by a slice with its cause, or
    // by command); a hold is no pass here: this picture has no opening, war or open event
    let owned: Vec<&str> = lanes(&plan, false)
        .iter()
        .map(|l| l.0)
        .chain(
            FAST_LANES
                .iter()
                .filter(|(n, _)| !crate::exec_owner_lanes::owned_by_core(&plan, n))
                .map(|(n, _)| fast_key(n)),
        )
        .collect();
    let mine: Vec<&str> = ["fuel", "fast:trade"]
        .into_iter()
        .filter(|l| owned.contains(l))
        .collect();
    assert!(
        !mine.is_empty(),
        "the slices own the fuel or the trade lane: {owned:?}"
    );
    // the wake ended the fuel lane's own day timer (set at its quiet turn in the full run): the
    // fuel rule judged again within the hour (its timer set anew at START + 1)
    assert!(
        row["inputs"]["woke"].to_string().contains("timers_ended"),
        "{row}"
    );
    if mine.contains(&"fuel") && fuel_timer.is_some_and(|t| t > START + 1) {
        assert_eq!(
            state.bad_set.get("mfuel:x").map(|s| s.0),
            Some(START + 1),
            "the fuel rule judged within the hour"
        );
    }
    let waits = lane_waits(&state, START + 1);
    for lane in mine {
        let s = served.iter().find(|(l, _)| l == lane);
        let held = state.sched.slice.held.get(lane).map(|h| h.1.clone());
        // turned this hour by command (a fast lane counts its name's turn, as `slice_turn` does)
        let wait = waits
            .get(lane)
            .or(waits.get(lane.trim_start_matches("fast:")));
        let turned = wait == Some(&0) || state.sched.slice.served.get(lane) == Some(&(START + 1));
        assert!(
            s.is_some_and(|(_, why)| why.to_string().contains("fuel")) || turned,
            "{lane} served within the hour: {served:?} held {held:?}"
        );
    }
}

/// ONE MOUSE ORDER PER SLICE (bed 44c6e68b: slices whose first lane sent several mouse orders
/// stood 2.6-7.7 s, 18-53 game hours at the recorded pace): within a slice's lane turn the
/// first mouse order goes; every order after it is deferred (owed to the lane's next slice, never
/// a refusal) and a read through a panel is cut; outside a slice nothing changes.
#[test]
fn a_slice_sends_at_most_one_mouse_order() {
    let mouse = Game::new(false);
    let m = Metered { inner: &mouse };
    let mut state = State::default();
    SLICE_INPUT_FROM.with(|c| c.set(Some(input_calls())));
    assert!(!slice_input_spent());
    let (ok, _) = state
        .act(&m, "l", "hoi4_production_set", json!({"line": 1}), "a")
        .unwrap();
    assert!(ok, "the slice's first mouse order goes");
    assert!(slice_input_spent());
    let sent = mouse.count("hoi4_production_set");
    let (ok, why) = state
        .act(&m, "l", "hoi4_production_set", json!({"line": 2}), "b")
        .unwrap();
    assert!(!ok && why.contains("one mouse order is spent"), "{why}");
    assert!(state.sched.deferred, "deferred: the lane is owed the rest");
    assert_eq!(
        mouse.count("hoi4_production_set"),
        sent,
        "the second order was not sent"
    );
    SLICE_INPUT_FROM.with(|c| c.set(None));
    assert!(!slice_input_spent(), "outside a slice nothing is held");
}

/// The alert ledger's turn on the core's published picture: an owned alert unanswered a game day
/// escalates its lane (raised, with the reason); a hold row the lane writes (any writer of the
/// decision record) answers it until its re-check hour, when the lane is woken again; no read
/// and no order is made (the turn takes no tools).
#[test]
fn the_alert_ledger_escalates_an_unanswered_alert_and_rechecks_a_held_one_on_its_date() {
    use crate::exec_core::{Picture, Section};
    let run = "alert-ledger-turn-test";
    let publish = |hour: GameHour| {
        let mut pic = Picture {
            hour,
            ..Default::default()
        };
        let body = json!({"alerts": [
            {"alert": "mio_traits", "frame": 57, "todo": "traits can be unlocked: hoi4_mios"},
            {"alert": "decisions_available", "frame": 42, "todo": "decisions can be taken: hoi4_decisions_list"},
            {"alert": null, "frame": 20, "todo": "unlabelled alert"}]});
        pic.sections.insert(
            "alerts".into(),
            Section {
                counter: 1,
                body: std::sync::Arc::new(body),
                hour,
                error: None,
            },
        );
        crate::exec_core::publish(run, &pic);
    };
    let mut state = State::default();
    crate::alert_ledger::drain();
    publish(START);
    assert!(
        alert_ledger_turn(&mut state, Some(run), START).is_empty(),
        "the appearance itself is no escalation"
    );
    // the decisions pool answers with a hold naming its re-check, written as any lane writes rows
    crate::owners::append_records(
        None,
        &[
            json!({"kind": "hold", "by": "pool:decisions", "hour": START + 2,
        "why": "no decision pays its cost", "recheck_hour": START + 48}),
        ],
    );
    publish(START + 24);
    let woke = alert_ledger_turn(&mut state, Some(run), START + 24);
    assert!(
        woke.iter()
            .any(|w| w[0] == "mio" && w[2]["escalated"] == true),
        "{woke:?}"
    );
    assert!(
        woke.iter().all(|w| w[0] != "decisions"),
        "held until its date: {woke:?}"
    );
    assert!(state
        .sched
        .slice
        .woken
        .get("mio")
        .is_some_and(|(_, why)| why.contains("escalated")));
    let day = state.alert_ledger.day_row(START + 24);
    let f20 = day["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["alert"] == "frame_20")
        .expect("unlabelled frame kept");
    assert!(
        f20["owner"].as_str().unwrap().contains("no hover read"),
        "{f20}"
    );
    assert!(f20["faulted_hour"].is_i64(), "an unowned alert is a fault");
    publish(START + 48);
    let woke = alert_ledger_turn(&mut state, Some(run), START + 48);
    assert!(
        woke.iter()
            .any(|w| w[0] == "decisions" && w[2]["escalated"] == false),
        "re-checked on its date: {woke:?}"
    );
    // an alerts read the core did not publish judges nothing
    assert!(alert_ledger_turn(&mut state, Some("no-such-run"), START + 200).is_empty());
}
