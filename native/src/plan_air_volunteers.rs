//! Air volunteers (builder 234, the owner 4 Dec 2026: "you send air manually ... by sending them to some airport that
//! the country you are supporting controls. Send usually the best planes."): a `volunteers` row of `kind: "air"` with
//! an `air` object is a rebase of our best fighter and close-air-support wings to an air base the helped country
//! controls, their missions over the war from there, a move to the next base the plan names as the host takes it, and
//! the way home when the row's `until` holds.
//!
//! The game's rules (1.20.1): the send-volunteers dialog carries a check box "Send Air Volunteers"
//! (interface/countrydiplomacyview.gui `checkbox_ask_for_air`; localisation REQUEST_AIR_VOLUNTEERS "Request permission
//! for up to N of our air wings to join the war as volunteers", REQUEST_AIR_VOLUNTEERS_SENT "Air volunteer permission
//! already received!"): the permission is asked with the land send. The wing cap: AIR_VOLUNTEER_PLANES_RATIO 0.2 of our
//! planes and AIR_VOLUNTEER_BASES_CAPACITY_LIMIT 0.1 of the host's air base capacity, counted in wings of
//! AIR_WING_AVERAGE_SIZE 100 (common/defines/00_defines.lua 447-448, 1306; CAN_SEND_AIR_VOLUNTEERS,
//! LIMITED_TO_AIR_VOLUNTEERS), plus `air_volunteer_cap` modifiers. The plan writes the two ratios in `air.limits` from
//! the defines (nothing is hardcoded here); the game's own check on the rebase decides in the end.
//!
//! Row: `{"id","target","kind":"air","after"?: <land row id>,"side"?,"when"?,"until"?,
//!        "air": {"missions"?: ["air_superiority","cas"], "max_planes"?, "limits"?: {"planes_ratio","base_ratio",
//!        "wing_size"}, "base_states"?: [state ids in the order of the front], "keep_home"?: [wing names], "why"}}`.
//! - waits for `after` (the land row) to be sent: the permission comes with that send;
//! - picks the best wings: newest airframe or equipment generation first, fighters before close air support at the
//!   same generation, then the larger wing; only wings at home and free (no mission over a region, not attached to an
//!   army, not named in `keep_home` or by name in `air_plan`), within the plane budget;
//! - the base: the first of `base_states` the host has an air base in, else the host's base with the most capacity;
//! - missions: each wing abroad with no mission flies its type's mission over its own base's state (its region);
//! - every 14 game days the base is judged again (a state earlier in `base_states` the host now holds);
//! - `until` holds: every wing abroad flies home to our base with the most free room; the row is then done.
use serde_json::{json, Value};

use super::{list, strings, text, GameHour, State, Tools, DAY};
use crate::error::Result;

/// A wing's mission as a volunteer (None: not a type the row sends). Fighters and close air support only: the
/// tactical bombers (medium airframes, which the war default flies as CAS) and carrier wings stay home.
fn volunteer_mission(kind: &str, allowed: &[String]) -> Option<&'static str> {
    let k = kind.to_lowercase();
    if k.starts_with("cv_") || k.starts_with("medium_plane") || k.contains("tac_bomber") {
        return None;
    }
    let m = super::war_mission(kind)?;
    let m = match m {
        "air_superiority" | "cas" => m,
        _ => return None,
    };
    (allowed.is_empty() || allowed.iter().any(|a| a == m)).then_some(m)
}

/// The generation of an airframe or plane equipment: its trailing number (small_plane_airframe_1 = 1,
/// fighter_equipment_2 = 2); 0 when it has none.
pub(super) fn generation(kind: &str) -> i64 {
    kind.rsplit('_')
        .next()
        .and_then(|t| t.parse().ok())
        .unwrap_or(0)
}

/// The wings to send, best first, within `budget` planes (None: no budget of ours, the game's cap decides; at most
/// `max_wings` then). Pure: from the hoi4_air rows.
pub(super) fn pick_wings(
    wings: &[Value],
    allowed: &[String],
    keep: &dyn Fn(&Value) -> bool,
    budget: Option<i64>,
    max_wings: usize,
) -> Vec<(String, &'static str, i64)> {
    let mut free: Vec<(&Value, &'static str)> = wings
        .iter()
        .filter(|w| w["abroad"] != json!(true))
        .filter(|w| !w["region"].is_object() && w["attached_army"].is_null())
        .filter(|w| w["transfer_to_base_id"].is_null())
        .filter(|w| !keep(w))
        .filter_map(|w| Some((w, volunteer_mission(text(&w["aircraft_type"]), allowed)?)))
        .collect();
    free.sort_by_key(|(w, m)| {
        (
            std::cmp::Reverse(generation(text(&w["aircraft_type"]))),
            *m != "air_superiority",
            std::cmp::Reverse(w["aircraft"].as_i64().unwrap_or(0)),
        )
    });
    let mut out = Vec::new();
    let mut planes = 0;
    for (w, m) in free {
        if out.len() >= max_wings {
            break;
        }
        let n = w["aircraft"].as_i64().unwrap_or(0);
        if n <= 0 || budget.is_some_and(|b| planes + n > b) {
            continue;
        }
        planes += n;
        out.push((text(&w["wing"]).to_string(), m, n));
    }
    out
}

/// The plane budget from the plan's ratios (the defines' AIR_VOLUNTEER_PLANES_RATIO and
/// AIR_VOLUNTEER_BASES_CAPACITY_LIMIT): the smaller of ratio x our planes and base ratio x the host's capacity, and
/// the row's `max_planes`. None when the plan names neither.
pub(super) fn budget(air: &Value, own_planes: i64, host_capacity: i64) -> Option<i64> {
    let l = &air["limits"];
    let mut out: Option<i64> = air["max_planes"].as_i64();
    let mut cap = |v: i64| out = Some(out.map_or(v, |o| o.min(v)));
    if let Some(r) = l["planes_ratio"].as_f64() {
        cap((r * own_planes as f64).floor() as i64);
    }
    if let Some(r) = l["base_ratio"].as_f64() {
        cap((r * host_capacity as f64).floor() as i64);
    }
    out
}

/// The host base to fly to: the first of `base_states` the host has a base in, else its largest base.
pub(super) fn host_base(host: &Value, prefer: &[i64]) -> Option<i64> {
    let bases = list(host, "air_bases");
    prefer
        .iter()
        .copied()
        .find(|s| bases.iter().any(|b| b["state_id"].as_i64() == Some(*s)))
        .or_else(|| {
            bases
                .iter()
                .max_by_key(|b| b["capacity"].as_i64().unwrap_or(0))
                .and_then(|b| b["state_id"].as_i64())
        })
}

fn ints(v: &Value) -> Vec<i64> {
    v.as_array()
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

fn act(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    tool: &str,
    args: Value,
    tag: &str,
) -> (bool, String) {
    match state.act(tools, lease, tool, args, tag) {
        Ok(r) => r,
        Err(e) => (false, format!("{}: {}", e.code, e.message)),
    }
}

/// One step of an air row (called by the volunteers lane for `kind: "air"`). Returns the line of an order given.
#[allow(clippy::too_many_arguments)]
pub(super) fn air_row(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    row: &Value,
    id: &str,
    base: &str,
    ended: bool,
    lease: &str,
    now: GameHour,
    notes: &mut Vec<String>,
) -> Result<Option<String>> {
    let air = &row["air"];
    if !air.is_object() {
        notes.push(format!(
            "{id}: air volunteers are a rebase (hoi4_air_rebase) of wings to {base}'s air base: the row needs an `air` object"
        ));
        return Ok(None);
    }
    let done_key = format!("volair:{id}:done");
    if state.done.contains_key(&done_key) || state.skipped(now, "volair_try", id) {
        return Ok(None);
    }
    // the plan's `air_volunteers` switch (fair_guard: allowed in FAIR by default; the way home always runs)
    if !ended && !crate::fair_guard::Run::from_plan(plan).allows("air_volunteers") {
        return Ok(None);
    }
    let after = text(&row["after"]);
    // the side: the land row's side once it was sent, else the row's target
    let tag = state
        .manage
        .volunteer_side
        .get(after)
        .cloned()
        .unwrap_or_else(|| base.to_string());
    let sent_key = format!("volair:{id}:sent");
    let sent = state.done.contains_key(&sent_key);
    let missions = strings(air, "missions");
    let read = |tools: &dyn Tools, host: Option<&str>| {
        let args = match host {
            Some(t) => json!({"host": t}),
            None => json!({"abroad": true}),
        };
        tools.call("hoi4_air", &args)
    };
    // home: every wing of ours abroad that this row sent flies to our base with the most free room
    if ended {
        if !sent {
            state.done.insert(done_key, now);
            return Ok(None);
        }
        let Ok(r) = read(tools, None) else {
            state.skip(now, "volair_try", id, DAY);
            return Ok(None);
        };
        let ours: Vec<String> = list(&r, "wings")
            .iter()
            .filter(|w| w["abroad"] == json!(true))
            .map(|w| text(&w["wing"]).to_string())
            .filter(|n| state.done.contains_key(&format!("volair:{id}:w:{n}")))
            .collect();
        if ours.is_empty() {
            state.done.insert(done_key, now);
            super::plan_manage::note(
                state,
                "volunteers",
                format!("{id}: every air volunteer is home"),
            );
            return Ok(None);
        }
        let planes: i64 = list(&r, "wings")
            .iter()
            .filter(|w| ours.iter().any(|n| n == text(&w["wing"])))
            .filter_map(|w| w["aircraft"].as_i64())
            .sum();
        let Some(home) = list(&r, "air_bases")
            .iter()
            .filter(|b| b["free"].as_i64().unwrap_or(0) >= planes)
            .max_by_key(|b| b["free"].as_i64().unwrap_or(0))
            .and_then(|b| b["state_id"].as_i64())
        else {
            notes.push(format!(
                "{id}: no own air base has room for {planes} planes coming home"
            ));
            state.skip(now, "volair_try", id, 7 * DAY);
            return Ok(None);
        };
        let (ok, why) = act(
            state,
            tools,
            lease,
            "hoi4_air_rebase",
            json!({"wings": ours, "state_id": home}),
            "vr",
        );
        // the game may hold volunteers for their recall lock: asked again in a week
        state.skip(now, "volair_try", id, if ok { DAY } else { 7 * DAY });
        return Ok(Some(format!(
            "air volunteers {id}: {} wing(s) home to state {home}: {ok} {why}",
            ours.len()
        )));
    }
    if !sent {
        if !after.is_empty() && !state.skipped(now, "volunteers_sent", after) {
            notes.push(format!(
                "{id}: waits for the land volunteers {after} (the air permission is asked with that send)"
            ));
            return Ok(None);
        }
        if !row["when"].is_null()
            && super::judge(state, tools, &row["when"], now) != crate::plan_predicate::Truth::True
        {
            return Ok(None);
        }
    }
    let Ok(r) = read(tools, Some(&tag)) else {
        notes.push(format!("{id}: {tag}'s air bases unreadable"));
        state.skip(now, "volair_try", id, DAY);
        return Ok(None);
    };
    let host = &r["host"];
    let prefer = ints(&air["base_states"]);
    let Some(to) = host_base(host, &prefer) else {
        notes.push(format!("{id}: {tag} has no air base"));
        state.skip(now, "volair_try", id, 7 * DAY);
        return Ok(None);
    };
    let wings = list(&r, "wings");
    let abroad: Vec<&Value> = wings
        .iter()
        .filter(|w| w["abroad"] == json!(true))
        .filter(|w| {
            state
                .done
                .contains_key(&format!("volair:{id}:w:{}", text(&w["wing"])))
        })
        .collect();
    if !sent {
        let own_planes: i64 = wings
            .iter()
            .filter(|w| w["abroad"] != json!(true))
            .filter_map(|w| w["aircraft"].as_i64())
            .sum();
        let capacity: i64 = list(host, "air_bases")
            .iter()
            .filter_map(|b| b["capacity"].as_i64())
            .sum();
        let size = air["limits"]["wing_size"].as_i64().filter(|s| *s > 0);
        let cap = budget(air, own_planes, capacity);
        // the game counts wings of `wing_size` planes: at most as many wings as the budget holds
        let max_wings = match (cap, size) {
            (Some(c), Some(s)) => (c / s).max(1) as usize,
            _ => 24,
        };
        let keep_home = strings(air, "keep_home");
        let keep = |w: &Value| {
            keep_home.iter().any(|k| k == text(&w["wing"]))
                || super::plan_manage::air_plan_pinned(plan, w)
        };
        let picked = pick_wings(wings, &missions, &keep, cap, max_wings);
        if picked.is_empty() {
            notes.push(format!(
                "{id}: no free fighter or close-air-support wing fits the budget {cap:?}"
            ));
            state.skip(now, "volair_try", id, 7 * DAY);
            return Ok(None);
        }
        let names: Vec<String> = picked.iter().map(|p| p.0.clone()).collect();
        let (ok, why) = act(
            state,
            tools,
            lease,
            "hoi4_air_rebase",
            json!({"wings": names, "state_id": to, "host": tag}),
            "vs",
        );
        // each wing judged by where it is now (a batch can be partly taken)
        let gone: Vec<String> = match read(tools, Some(&tag)) {
            Ok(after) => list(&after, "wings")
                .iter()
                .filter(|w| w["abroad"] == json!(true) || w["transfer_to_base_id"].is_i64())
                .map(|w| text(&w["wing"]).to_string())
                .filter(|n| names.contains(n))
                .collect(),
            Err(_) if ok => names.clone(),
            Err(_) => Vec::new(),
        };
        for n in &gone {
            state.done.insert(format!("volair:{id}:w:{n}"), now);
        }
        if !gone.is_empty() {
            state.done.insert(sent_key, now);
            state.done.insert(format!("volair:{id}:at"), now);
        }
        state.skip(
            now,
            "volair_try",
            id,
            if gone.is_empty() { 7 * DAY } else { DAY / 4 },
        );
        let planes: i64 = picked.iter().map(|p| p.2).sum();
        return Ok(Some(format!(
            "air volunteers {id}: {} wing(s), {planes} planes ({}) to {tag}'s base in state {to} (budget {cap:?}): {ok} {why}",
            names.len(),
            picked
                .iter()
                .map(|(n, m, p)| format!("{n} {m} {p}"))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    // forward: every 14 days the base is judged again
    let judged = state
        .done
        .get(&format!("volair:{id}:at"))
        .copied()
        .unwrap_or(now);
    if now - judged >= 14 * DAY {
        state.done.insert(format!("volair:{id}:at"), now);
        let away: Vec<String> = abroad
            .iter()
            .filter(|w| w["air_base"]["state_id"].as_i64() != Some(to))
            .filter(|w| w["transfer_to_base_id"].is_null())
            .map(|w| text(&w["wing"]).to_string())
            .collect();
        if !away.is_empty() && !prefer.is_empty() {
            let (ok, why) = act(
                state,
                tools,
                lease,
                "hoi4_air_rebase",
                json!({"wings": away, "state_id": to, "host": tag}),
                "vf",
            );
            return Ok(Some(format!(
                "air volunteers {id}: {} wing(s) forward to {tag}'s base in state {to}: {ok} {why}",
                away.len()
            )));
        }
    }
    // missions: a wing abroad with none flies its type's mission over its own base's state
    for mission in ["air_superiority", "cas"] {
        let idle: Vec<(String, i64)> = abroad
            .iter()
            .filter(|w| !w["region"].is_object())
            .filter(|w| volunteer_mission(text(&w["aircraft_type"]), &missions) == Some(mission))
            .filter(|w| !state.skipped(now, "volair_wing", text(&w["wing"])))
            .filter_map(|w| {
                let at = w["air_base"]["state_id"].as_i64().filter(|s| *s > 0)?;
                Some((text(&w["wing"]).to_string(), at))
            })
            .collect();
        let Some(&(_, base_state)) = idle.first() else {
            continue;
        };
        let names: Vec<String> = idle
            .iter()
            .filter(|(_, s)| *s == base_state)
            .map(|(n, _)| n.clone())
            .collect();
        // builder 241: air support of the land force: over the state its armies attack (the war step's target),
        // else over the base's own state; refused there (out of range), the base's state next time
        let target = super::plan_volunteers::force_target(state, plan, after)
            .filter(|_| !state.skipped(now, "volair_over", id));
        let over = target.unwrap_or(base_state);
        let (ok, why) = act(
            state,
            tools,
            lease,
            "hoi4_air_mission",
            json!({"wings": names, "mission": mission, "state_id": over}),
            "vm",
        );
        for n in &names {
            state.skip(now, "volair_wing", n, if ok { 3 * DAY } else { DAY });
        }
        if !ok && target.is_some() {
            state.skip(now, "volair_over", id, 14 * DAY);
        }
        return Ok(Some(format!(
            "air volunteers {id}: {} wing(s) {mission} over state {over} in {tag}: {ok} {why}",
            names.len()
        )));
    }
    if abroad.is_empty() && now - state.done.get(&sent_key).copied().unwrap_or(now) > 30 * DAY {
        notes.push(format!(
            "{id}: no wing of ours is abroad 30 days after the send"
        ));
    }
    state.skip(now, "volair_try", id, DAY);
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// film179's start air force (1936.01.01 snapshot) as hoi4_air rows, with SPR's bases.
    fn read(abroad: &[&str], spr: &[(i64, i64)]) -> Value {
        let w = |n: &str, t: &str, p: i64, s: i64| {
            json!({"wing": n, "aircraft_type": t, "aircraft": p, "air_base": {"state_id": s},
                   "abroad": abroad.contains(&n), "region": null, "attached_army": null})
        };
        json!({"wings": [
            w("Jagdgeschwader 136", "small_plane_airframe_0", 40, 52),
            w("Kampfgeschwader 154", "medium_plane_airframe_0", 82, 52),
            w("Jagdgeschwader 134", "small_plane_airframe_0", 60, 57),
            w("JG 1 'Oesau'", "small_plane_airframe_0", 57, 57),
            w("Jagdgeschwader 132", "small_plane_airframe_0", 79, 64),
            w("Sturzkampfgeschwader 162", "small_plane_cas_airframe_0", 100, 66),
            w("Jagdgeschwader 232", "small_plane_airframe_1", 80, 763),
            w("LG 'Greifswald'", "transport_plane_equipment_1", 80, 64)],
            "air_bases": [{"state_id": 64, "free": 500}, {"state_id": 66, "free": 200}],
            "host": {"tag": "SPR", "air_bases": spr.iter().map(|(s, c)| json!({"state_id": s, "capacity": c})).collect::<Vec<_>>()}})
    }

    struct Fake {
        read: RefCell<Value>,
        calls: RefCell<Vec<(String, Value)>>,
    }
    impl Tools for Fake {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            if name == "hoi4_air" {
                return Ok(self.read.borrow().clone());
            }
            // a rebase abroad starts a transfer (the wing reads `transfer_to_base_id` until it lands)
            if name == "hoi4_air_rebase" && args.get("host").is_some() {
                let names = args["wings"].clone();
                for w in self.read.borrow_mut()["wings"].as_array_mut().unwrap() {
                    if names.as_array().unwrap().contains(&w["wing"]) {
                        w["transfer_to_base_id"] = json!(9001);
                    }
                }
            }
            Ok(json!({"receipt": {"status": "Verified"}}))
        }
    }

    fn orders(f: &Fake) -> Vec<(String, Value)> {
        f.calls
            .borrow()
            .iter()
            .filter(|(n, _)| n != "hoi4_air")
            .cloned()
            .collect()
    }

    #[test]
    fn the_best_free_fighters_and_cas_go_first_within_the_budget() {
        let r = read(&[], &[]);
        let none = |_: &Value| false;
        // 0.2 x 578 planes (no transport, no bomber counted by type) = budget 115 by the planes ratio
        let air = json!({"limits": {"planes_ratio": 0.2, "base_ratio": 0.1}});
        let cap = budget(&air, 578, 3000);
        assert_eq!(cap, Some(115));
        let picked = pick_wings(list(&r, "wings"), &[], &none, cap, 24);
        // the newest airframe first (the Bf 109 wing on airframe 1), then the largest fitting fighter
        assert_eq!(picked[0].0, "Jagdgeschwader 232");
        assert!(picked.iter().map(|p| p.2).sum::<i64>() <= 115);
        assert!(picked.iter().all(|p| p.1 != "port_strike"));
        // no budget: fighters by generation, then CAS; bombers and the transport stay home
        let all = pick_wings(list(&r, "wings"), &[], &none, None, 24);
        let names: Vec<&str> = all.iter().map(|p| p.0.as_str()).collect();
        assert_eq!(names[0], "Jagdgeschwader 232");
        assert!(names.contains(&"Sturzkampfgeschwader 162"));
        assert!(!names.contains(&"Kampfgeschwader 154"));
        assert!(!names.contains(&"LG 'Greifswald'"));
        // a wing the plan keeps home is not sent; the base ratio binds a small host
        let keep = |w: &Value| text(&w["wing"]) == "Jagdgeschwader 232";
        assert_eq!(
            pick_wings(list(&r, "wings"), &[], &keep, None, 1)[0].0,
            "Jagdgeschwader 132"
        );
        assert_eq!(budget(&air, 1000, 800), Some(80));
    }

    #[test]
    fn the_host_base_is_the_first_named_state_it_holds_else_its_largest() {
        let host = json!({"air_bases": [{"state_id": 175, "capacity": 400}, {"state_id": 168, "capacity": 1000}]});
        assert_eq!(host_base(&host, &[171, 175]), Some(175));
        assert_eq!(host_base(&host, &[171]), Some(168));
        assert_eq!(host_base(&json!({}), &[171]), None);
    }

    #[test]
    fn the_air_volunteers_fly_over_the_state_the_land_force_attacks() {
        // builder 241: air support of the force: its missions go where the war step sends the legions
        let plan = json!({"volunteers": [{"id": "vol_spain_land", "kind": "land", "target": "SPR",
            "form": {"armies": [{"army": "Legion Condor"}, {"army": "Legion Condor II"}]}}]});
        let row = json!({"id": "vol_spain_air", "target": "SPR", "kind": "air", "after": "vol_spain_land",
            "air": {"missions": ["air_superiority", "cas"], "base_states": [175]}});
        let tools = Fake {
            read: RefCell::new(read(&["Jagdgeschwader 232"], &[(175, 1000)])),
            calls: RefCell::new(Vec::new()),
        };
        tools.read.borrow_mut()["wings"][6]["air_base"]["state_id"] = json!(175);
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.8.20").unwrap();
        state.skip(t0, "volunteers_sent", "vol_spain_land", 1_000_000 * DAY);
        state.done.insert("volair:vol_spain_air:sent".into(), t0);
        state
            .done
            .insert("volair:vol_spain_air:w:Jagdgeschwader 232".into(), t0);
        state.war_assign.insert("Legion Condor II".into(), 793);
        let mut notes = Vec::new();
        let out = air_row(
            &mut state,
            &tools,
            &plan,
            &row,
            "vol_spain_air",
            "SPR",
            false,
            "l",
            t0 + 1,
            &mut notes,
        )
        .unwrap()
        .unwrap();
        assert!(
            out.contains("air_superiority over state 793"),
            "{out} {notes:?}"
        );
    }

    #[test]
    fn an_air_row_waits_for_the_land_send_then_rebases_flies_and_comes_home() {
        let plan = json!({"volunteers": []});
        let row = json!({"id": "vol_spain_air", "target": "SPR", "kind": "air", "after": "vol_spain_land",
            "until": "date >= 1939.5.1",
            "air": {"missions": ["air_superiority", "cas"], "limits": {"planes_ratio": 0.2, "base_ratio": 0.1,
                "wing_size": 100}, "base_states": [175]}});
        let tools = Fake {
            read: RefCell::new(read(&[], &[(175, 1000), (168, 2000)])),
            calls: RefCell::new(Vec::new()),
        };
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.8.1").unwrap();
        let mut notes = Vec::new();
        // the land row is not sent yet: nothing
        let out = air_row(
            &mut state,
            &tools,
            &plan,
            &row,
            "vol_spain_air",
            "SPR",
            false,
            "l",
            t0,
            &mut notes,
        )
        .unwrap();
        assert_eq!(out, None);
        assert!(
            notes[0].contains("waits for the land volunteers"),
            "{notes:?}"
        );
        // sent: the best wings within 0.2 x 578 = 115 planes go to SPR's base in state 175
        state.skip(t0, "volunteers_sent", "vol_spain_land", 1_000_000 * DAY);
        let out = air_row(
            &mut state,
            &tools,
            &plan,
            &row,
            "vol_spain_air",
            "SPR",
            false,
            "l",
            t0 + 1,
            &mut notes,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("to SPR's base in state 175"), "{out}");
        let o = orders(&tools);
        assert_eq!(o[0].0, "hoi4_air_rebase");
        assert_eq!(o[0].1["host"], json!("SPR"));
        assert_eq!(o[0].1["state_id"], json!(175));
        assert_eq!(o[0].1["wings"], json!(["Jagdgeschwader 232"]));
        // arrived (the read marks it abroad at 175): it flies superiority over its base's state
        *tools.read.borrow_mut() = read(&["Jagdgeschwader 232"], &[(175, 1000)]);
        tools.read.borrow_mut()["wings"][6]["air_base"]["state_id"] = json!(175);
        let out = air_row(
            &mut state,
            &tools,
            &plan,
            &row,
            "vol_spain_air",
            "SPR",
            false,
            "l",
            t0 + DAY,
            &mut notes,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("air_superiority over state 175"), "{out}");
        // `until`: home to our base with the most free room, then done
        let t1 = crate::plan_predicate::date_hour("1939.5.2").unwrap();
        let out = air_row(
            &mut state,
            &tools,
            &plan,
            &row,
            "vol_spain_air",
            "SPR",
            true,
            "l",
            t1,
            &mut notes,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("home to state 64"), "{out}");
        let last = orders(&tools).pop().unwrap();
        assert_eq!(last.1["state_id"], json!(64));
        assert!(last.1.get("host").is_none());
        *tools.read.borrow_mut() = read(&[], &[]);
        air_row(
            &mut state,
            &tools,
            &plan,
            &row,
            "vol_spain_air",
            "SPR",
            true,
            "l",
            t1 + 2 * DAY,
            &mut notes,
        )
        .unwrap();
        assert!(state.done.contains_key("volair:vol_spain_air:done"));
    }
}
