//! The politics lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.
#![allow(unused_imports)]

use super::*;

/// The done-memory and skip-timer key of the plan's `politics` pick at `index`.
pub(super) fn politics_key(index: usize, pick: &Value) -> String {
    item_id(pick).map_or_else(
        || format!("pol:{index}:{}", text(&pick["idea"])),
        |id| format!("pol:id:{id}"),
    )
}

/// A politics refusal that says the pick is already in force (the seat holds it, or the country
/// has the idea); pure.
pub(crate) fn politics_already_held(why: &str) -> bool {
    let w = why.to_lowercase();
    w.contains("already holds") || w.contains("already active") || w.contains("already has")
}

/// Politics as a fast lane: at most once a game day unless it bought something, so power the
/// pass's slow lanes would leave banked is spent within a day (cmps1/cmph1, 27 Nov 2026: in the
/// 1939 opening the pass reached politics only on day 27 while the power stood at 1,077-1,136).
/// Its reads are the power (a memory read) and, when there is something to buy, one options read.
pub(super) fn politics_fast_lane(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if plan["scheduler"]["politics_fast"] == json!(false) || state.skipped(now, "polfast", "x") {
        return Ok(None);
    }
    let out = politics_step(state, tools, plan, lease, now)?;
    if out.is_none() {
        state.skip(now, "polfast", "x", DAY);
    }
    Ok(out)
}

/// Politics (tick step 4): the plan's one-shot picks, then the standing political-power policy
/// (`politics_auto`, plan_manage.rs) for the power the picks leave unspent.
pub(super) fn politics_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let mut political_power: Option<f64> = None;
    // The cost of earlier picks the power cannot pay yet: a later pick spends only the power
    // above it, so the plan's order holds (live 16 Nov 2026: a 50-point pick listed third took
    // the power twice while the 150-point stability pick listed second waited all war).
    let mut held_back = 0.0;
    for (index, pick) in list(plan, "politics").iter().enumerate() {
        let key = politics_key(index, pick);
        if state.done.contains_key(&key) || state.skipped(now, "pol", &key) {
            continue;
        }
        // A gated pick (a law behind war support or a war) waits until its gate holds.
        if !pick["when"].is_null() && !judge(state, tools, &pick["when"], now).is_true() {
            continue;
        }
        // already in force (the save, an event or an earlier buy put it there): done, no order
        if plan_manage::politics_pick_held(
            state,
            tools,
            lease,
            text(&pick["category"]),
            &pick["slot"],
            text(&pick["idea"]),
            now,
        ) {
            state.done.insert(key.clone(), now);
            plan_manage::note(
                state,
                "politics",
                format!("{} already holds its seat: done without an order", text(&pick["idea"])),
            );
            continue;
        }
        if political_power.is_none() {
            political_power = tools
                .call("hoi4_economy", &json!({}))
                .ok()
                .and_then(|e| e["political_power"]["raw_signed"].as_f64())
                .map(|raw| raw / 100_000.0);
        }
        // Not before the power has grown since the last refusal (the backoff sets how often),
        // nor below the pick's own "cost" when the plan names it (above what earlier picks wait
        // for); no amount is kept in code (it was 15 points). A
        // power that cannot be read is no reason to try: the game refused such a blind try
        // and the refusal let the standing policy spend the power the pick was waiting for.
        let need = pick["cost"].as_f64().unwrap_or(0.0);
        match political_power {
            Some(pp) => {
                let since = state
                    .pol_pp_at_fail
                    .get(&key)
                    .map_or(f64::MIN, |p| p.next_up());
                if pp < need + held_back {
                    held_back += need;
                    continue;
                }
                // Waiting only for the power to grow since its last refusal (a refusal that was not the
                // price: a focus or a law first): it holds no power back for later picks.
                if pp < since {
                    continue;
                }
            }
            None if need > 0.0 => continue,
            None => {}
        }
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_politics_choose",
            json!({"category": pick["category"], "slot": pick["slot"], "idea": pick["idea"]}),
            "po",
        )?;
        // a pick already in force is done: "already holds" (the seat) and "already active" (an
        // idea the country has: cmps1, 27 Nov 2026, war_economy refused as already active kept
        // its 150 in the reserve for the rest of the run)
        if ok || politics_already_held(&why) {
            state.pol_fails.remove(&key);
            state.pol_pp_at_fail.remove(&key);
            state.done.insert(key, now);
        } else {
            if let Some(pp) = political_power {
                state.pol_pp_at_fail.insert(key.clone(), pp);
            }
            // Usually short of political power. Each attempt opens the politics screen, so
            // back off (3, 6, 12 ... 30 days) instead of retrying every game day.
            let fails = state.pol_fails.entry(key.clone()).or_insert(0);
            *fails += 1;
            let days = (3u64 << (*fails - 1).min(4)).min(30);
            state.skip(now, "pol", &key, days as GameHour * DAY);
        }
        return Ok(Some(format!(
            "politics {} : {ok} {why}",
            text(&pick["idea"])
        )));
    }
    plan_manage::politics_auto_step(state, tools, plan, lease, now)
}


#[cfg(test)]
mod held_pick_tests {
    use super::*;
    use std::cell::RefCell;

    struct Game {
        calls: RefCell<Vec<(String, Value)>>,
    }
    impl Tools for Game {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls.borrow_mut().push((name.into(), args.clone()));
            if args.get("request_id").is_some() {
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            Ok(match name {
                "hoi4_politics_options" => json!({"slots": [
                    {"slot": 0, "current": "adviser_a"}, {"slot": 1, "current": null}]}),
                "hoi4_economy" => json!({"political_power": {"raw_signed": 40_000_000}}),
                _ => json!({}),
            })
        }
    }

    #[test]
    fn a_plan_pick_the_read_shows_held_is_done_without_an_order_and_the_next_pick_goes() {
        let g = Game { calls: RefCell::new(Vec::new()) };
        let plan = json!({"politics": [
            {"id": "a", "category": "political_advisor", "slot": 0, "idea": "adviser_a", "cost": 150},
            {"id": "b", "category": "political_advisor", "slot": 1, "idea": "adviser_b", "cost": 150}],
            "politics_auto": false});
        let mut state = State::default();
        politics_step(&mut state, &g, &plan, "l", 60_787_800).unwrap();
        let chosen: Vec<String> = g
            .calls
            .borrow()
            .iter()
            .filter(|(n, a)| n == "hoi4_politics_choose" && a.get("request_id").is_some())
            .map(|(_, a)| a["idea"].as_str().unwrap_or("").to_string())
            .collect();
        assert_eq!(chosen, vec!["adviser_b"]);
        assert!(state.done.contains_key("pol:id:a"));
    }
}
