//! The extras lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.

use super::*;

/// Whether the doctrines read shows `id` taken: a folder's grand doctrine or a track's
/// subdoctrine (an object with its `id`, or the bare key); pure.
pub(super) fn doctrine_taken(read: &Value, id: &str) -> bool {
    let is = |v: &Value| v.as_str() == Some(id) || v["id"].as_str() == Some(id);
    list(read, "folders").iter().any(|f| {
        is(&f["grand_doctrine"]) || list(f, "tracks").iter().any(|t| is(&t["subdoctrine"]))
    })
}

/// The experience the doctrines read shows for `id` (a grand doctrine or subdoctrine on offer):
/// the game's price with its reduction, else the read's base cost; pure.
pub(super) fn doctrine_price(read: &Value, id: &str) -> Option<f64> {
    list(read, "folders").iter().find_map(|f| {
        list(f, "available_grand_doctrines")
            .iter()
            .chain(
                list(f, "tracks")
                    .iter()
                    .flat_map(|t| list(t, "available_subdoctrines").iter()),
            )
            .find(|o| text(&o["id"]) == id)
            .and_then(|o| {
                o["estimated_cost_after_reduction"]
                    .as_f64()
                    .or_else(|| o["xp_cost"].as_f64())
            })
    })
}

/// Whether the core's experience owner adopts the doctrines (the ownership table): the tick's
/// fill and its plan rows stand down, the core takes the plan's rows as its first rank.
pub fn doctrines_core_owned(plan: &Value) -> bool {
    crate::ownership::owner_of(
        "hoi4_doctrine_adopt",
        crate::ownership::Facts::of(plan, false),
    )
    .is_some_and(|o| o.starts_with("core:"))
}

/// Experience never idles on an empty doctrine slot (the experience owner, `crate::owners`).
/// Once a game day: every folder without a grand doctrine takes one and every empty track takes a
/// subdoctrine once the folder's experience covers its price above the reserve. Ranks: the
/// plan's `doctrine_defaults.<folder>` then the evaluators' ranking (`idle_sinks.<pool>.rank`)
/// first (the best named one the experience pays for, else the folder waits for it); with
/// neither, valued by the unmet targets the folder's experience serves (plan targets, CONTRACT
/// "targets and weights"); the doctrines read carries no effects per option, so inside a folder
/// the price breaks the tie and the record says so ("no valuation: cheapest"). A pending plan
/// `doctrines` entry for a folder holds that folder's experience; a dated saving
/// (`idle_sinks.<pool>.saving_for`) holds its pool. Experience kept back:
/// `manage.xp_reserve.<army|navy|air>` plus every spend the plan's `xp_budget` lists ahead. A
/// refused option is held until its folder's grand doctrine, its slot's offers or its price
/// change, and the slot takes the next option at once. `manage.off` "doctrines" stops it.
pub(super) fn doctrine_fill(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if strings(&plan["manage"], "off")
        .iter()
        .any(|r| r == "doctrines")
        || doctrines_core_owned(plan)
        || state.skipped(now, "docfill", "x")
    {
        return Ok(None);
    }
    // once a game day: experience that arrives is spent the day it pays for an option
    state.skip(now, "docfill", "x", DAY);
    let read = tools.call("hoi4_doctrines", &json!({"include_catalog": true}))?;
    // one line per folder or track for the doctrines note (the omission row's reason)
    let mut lines: Vec<String> = Vec::new();
    let pending: HashSet<String> = list(plan, "doctrines")
        .iter()
        .enumerate()
        .filter(|(index, entry)| {
            let key =
                item_id(entry).map_or_else(|| format!("doc:{index}"), |id| format!("doc:id:{id}"));
            !state.done.contains_key(&key)
        })
        .map(|(_, e)| match text(&e["folder"]) {
            "" => "land".to_string(),
            "navy" => "naval".to_string(),
            f => f.to_string(),
        })
        .collect();
    let mut reserve: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    let mut preferred: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    let mut ranked_of: HashMap<String, Vec<plan_sinks::Ranked>> = HashMap::new();
    let mut open: Vec<Value> = Vec::new();
    for folder in list(&read, "folders") {
        let key = text(&folder["folder"]);
        if key.is_empty() || pending.contains(key) {
            continue;
        }
        let kind = crate::owners::xp_kind(key);
        if !reserve.contains_key(kind) {
            // every spend the plan's xp_budget lists comes before a default fill (plan_xp.rs)
            // the plan's budget for template and design changes is kept back only while a
            // target those changes serve is unmet (with no targets at all the budget stands)
            let targets = crate::owners::targets(plan);
            let called = targets.is_empty()
                || targets
                    .iter()
                    .any(|t| crate::owners::folder_serves(key, &t.kind));
            let ahead = if called {
                plan_xp::ahead(state, tools, plan, kind, &plan_xp::Spender::Unlisted, now).0
            } else {
                0.0
            };
            // the spirit the core's experience lane valued above every doctrine per point
            let spirit = state.xp_spirit_first.get(kind).cloned();
            if let Some((name, cost)) = &spirit {
                lines.push(format!("{kind} experience: {cost:.0} kept for the officer corps spirit {name} (worth more per point than the doctrines offered)"));
            }
            let r = plan["manage"]["xp_reserve"][kind].as_f64().unwrap_or(0.0)
                + ahead
                + spirit.map_or(0.0, |s| s.1);
            reserve.insert(kind.to_string(), r);
        }
        let pool = plan_sinks::xp_pool(kind);
        if let Some(why) = plan_sinks::saving(plan, pool, now) {
            let xp = crate::owners::Doctrines::experience(&read, folder);
            lines.push(format!(
                "{key}: {xp:.0} experience held, {}: {why}",
                plan_manage::LEFT_BY_PLAN
            ));
            continue;
        }
        let ranked = plan_sinks::rank(plan, pool, key);
        let mut named: Vec<String> = strings(&plan["doctrine_defaults"], key);
        for r in &ranked {
            if !named.contains(&r.id) {
                named.push(r.id.clone());
            }
        }
        preferred.insert(key.to_string(), named);
        ranked_of.insert(key.to_string(), ranked);
        open.push(folder.clone());
    }
    let mut seen = read.clone();
    seen["folders"] = json!(open);
    let pic = crate::owners::picture_with(now, &[(crate::owners::doctrines_read(), seen.clone())]);
    let held = state.owner_held.clone();
    let owner = crate::owners::Doctrines {
        held: &held,
        reserve,
        rows: std::collections::BTreeSet::new(),
        preferred,
    };
    let mut records: Vec<Value> = Vec::new();
    let mut done: Vec<String> = Vec::new();
    for sv in owner.verdicts(&pic, plan) {
        let crate::owners::Verdict::Take {
            choice,
            rank,
            why: owner_why,
            ..
        } = &sv.verdict
        else {
            if let crate::owners::Verdict::Hold { why } = &sv.verdict {
                lines.push(why.clone());
            }
            records.push(crate::owners::record(
                "doctrines",
                now,
                &sv,
                "hoi4_doctrine_adopt",
                json!({}),
            ));
            continue;
        };
        let key = text(&choice.data["folder"]).to_string();
        let id = choice.id.clone();
        let cost = choice.data["cost"].as_f64().unwrap_or(0.0);
        let xp = list(&seen, "folders")
            .iter()
            .find(|f| text(&f["folder"]) == key)
            .map_or(0.0, |f| crate::owners::Doctrines::experience(&seen, f));
        let c = crate::exec_pool::Choice {
            id: id.clone(),
            cause: choice.cause.clone(),
            data: choice.data.clone(),
        };
        let order = crate::exec_pool::Pool::order(&owner, &c, &pic);
        records.push(crate::owners::record(
            "doctrines",
            now,
            &sv,
            "hoi4_doctrine_adopt",
            json!({"cause": c.cause}),
        ));
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_doctrine_adopt",
            order.args.clone(),
            "df",
        )?;
        if !ok {
            // held until its dependency changes: never the same refused order again
            state.owner_held.insert(
                crate::owners::held_key("doctrines", &id),
                crate::owners::Doctrines::dependency(&c),
            );
        }
        let reason = match *rank {
            2 => ranked_of
                .get(&key)
                .and_then(|ranked| {
                    ranked.iter().position(|r| r.id == id).map(|at| {
                        let r = &ranked[at];
                        format!(
                            "by value {:.4}, rank {} of {} ({}){}",
                            r.value,
                            at + 1,
                            ranked.len(),
                            text(
                                &plan["idle_sinks"]
                                    [plan_sinks::xp_pool(crate::owners::xp_kind(&key))]
                                    ["evaluator"]
                            ),
                            if r.why.is_empty() {
                                String::new()
                            } else {
                                format!(": {}", r.why)
                            }
                        )
                    })
                })
                .unwrap_or_else(|| "the plan's doctrine_defaults".to_string()),
            _ => owner_why.clone(),
        };
        let slot = match choice.data["track"].as_str() {
            Some(track) => format!("{key}/{track}: {id}"),
            None => format!("{key}: grand doctrine {id}"),
        };
        plan_manage::note(
            state,
            "doctrines_by_value",
            format!("{slot} for {cost:.0} of {xp:.0} xp, no plan row due, {reason}: {ok}"),
        );
        done.push(format!(
            "doctrine fill {slot} ({cost:.0} of {xp:.0} xp; {reason}): {ok} {why}"
        ));
    }
    crate::owners::append_records(state.issues.run_dir(), &records);
    if !lines.is_empty() {
        plan_manage::note(state, "doctrines", lines.join("; "));
    }
    Ok((!done.is_empty()).then(|| done.join("; ")))
}

/// Routine domains the player tends to forget, one action per tick:
///   special_projects see [`special_projects_step`];
///   doctrines [{"id","folder":"land","grand_doctrine"?,"track"?,"subdoctrine"?,"xp":100},..]  the
///                    next entry is adopted once that folder's experience reaches "xp" (old shape
///                    {"doctrine","track"} still read); see the module docs;
///   air {"war_missions":true}  in war, standing-by fighters fly air superiority and CAS wings
///                    close air support over our first border state with an enemy;
///                    "operations": the same only while an operation executes or its
///                    declaration is being prepared (not in the quiet months of a war).
pub(super) fn extras_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if let Some(step) = special_projects_step(state, tools, plan, lease, now)? {
        return Ok(Some(step));
    }
    let doctrines = list(plan, "doctrines");
    if !doctrines.is_empty() && !doctrines_core_owned(plan) && !state.skipped(now, "doccheck", "x")
    {
        state.skip(now, "doccheck", "x", 7 * DAY);
        let read = tools.call("hoi4_doctrines", &json!({}))?;
        for (index, entry) in doctrines.iter().enumerate() {
            let key =
                item_id(entry).map_or_else(|| format!("doc:{index}"), |id| format!("doc:id:{id}"));
            // What to adopt: the grand doctrine, the subdoctrine on its track, or (old shape,
            // kept for one release) `doctrine` with an optional `track`. An entry naming both
            // a grand doctrine and a subdoctrine adopts the grand doctrine first.
            let grand = entry["grand_doctrine"].as_str().filter(|g| !g.is_empty());
            let sub = entry["subdoctrine"]
                .as_str()
                .or_else(|| entry["doctrine"].as_str())
                .filter(|d| !d.is_empty());
            let grand_key = format!("{key}:grand");
            // A done entry is read against the game, not only plan_state (bu141a-c:
            // Grand Battleplan was counted done from a refusal that said "already holds" and the
            // game read Mobile Warfare all build-up and in both war legs): a grand doctrine the
            // game does not hold, or a subdoctrine whose track stands empty, is open again unless
            // the entry was dropped after the game refused it three times.
            for (k, d) in [(grand_key.as_str(), grand), (key.as_str(), sub.or(grand))] {
                let Some(d) = d else { continue };
                if !state.done.contains_key(k)
                    || list(&read, "folders").is_empty()
                    || state.doc_refused.get(k).copied().unwrap_or(0) >= 3
                    || doctrine_taken(&read, d)
                {
                    continue;
                }
                let is_grand = k == grand_key || sub.is_none();
                let track_empty = entry["track"].as_str().is_some_and(|t| {
                    list(&read, "folders").iter().any(|f| {
                        list(f, "tracks")
                            .iter()
                            .any(|x| text(&x["track"]) == t && x["subdoctrine"].is_null())
                    })
                });
                if is_grand || track_empty {
                    state.done.remove(k);
                    plan_manage::note(
                        state,
                        "doctrines",
                        format!("{d}: counted done but the game does not hold it: open again"),
                    );
                }
            }
            if state.done.contains_key(&key) {
                continue;
            }
            let (part_key, doctrine, track) = match (grand, sub) {
                (Some(g), Some(_)) if !state.done.contains_key(&grand_key) => (grand_key, g, None),
                (_, Some(d)) => (key.clone(), d, entry["track"].as_str()),
                (Some(g), None) => (key.clone(), g, None),
                // nothing to adopt: the entry is not this step's to fix
                (None, None) => continue,
            };
            // already the game's (the start doctrine, a focus, an earlier run): done, so it
            // neither holds the folder's experience nor keeps the fill off the folder's empty
            // tracks (t1939n: the plan's first land entry, mobile_infantry, was
            // the infantry track's since the start; it waited on experience holds all war and
            // the armour track stayed empty with 105-117 army experience banked)
            if doctrine_taken(&read, doctrine) {
                state.doc_xp.remove(&part_key);
                state.done.insert(part_key, now);
                continue;
            }
            if state.skipped(now, "doc", &part_key) {
                // refused by the game for a reason other than experience (not offered, slot
                // filled, a precondition): the next entry may spend meanwhile (bu141:
                // siege_artillery, never offered, held the army queue for a year with 331
                // experience banked); a wait for experience still holds the queue
                // a wait for experience no longer holds the queue either: the next affordable
                // entry spends
                continue;
            }
            let folder = entry["folder"].as_str().unwrap_or("land");
            let kind = match folder {
                "air" => "air",
                "naval" | "navy" => "navy",
                _ => "army",
            };
            let xp = read["experience"][kind]["value"].as_f64().unwrap_or(0.0);
            // the price the game's read shows for this doctrine (its cost reduction applied),
            // else the plan's estimate, else none: then the game's Unlock decides alone (owner,
            // no cost in code; it was 100 for every entry without `xp`)
            let price = doctrine_price(&read, doctrine).or_else(|| entry["xp"].as_f64());
            let cost = price.unwrap_or(0.0);
            // the spends the plan's xp_budget lists before this doctrine (templates, officer
            // corps, designs) are paid first (plan_xp.rs)
            let who = item_id(entry).map_or(plan_xp::Spender::Unlisted, |id| {
                plan_xp::Spender::Ref(format!("doctrine:{id}"))
            });
            let (before, names) = plan_xp::ahead(state, tools, plan, kind, &who, now);
            if xp < cost + before {
                if before > 0.0 {
                    plan_manage::note(
                        state,
                        "doctrines",
                        format!(
                            "{doctrine}: {xp:.0} {kind} experience, {before:.0} held for {} first",
                            names.join(", ")
                        ),
                    );
                } else {
                    // the lane says what it waits for (g115a: 125 days without a
                    // doctrine action or a note while army experience went 0 -> 5)
                    plan_manage::note(
                        state,
                        "doctrines",
                        format!(
                            "{doctrine}: waits for {cost:.0} {kind} experience ({xp:.0} held{})",
                            if price.is_none() {
                                "; price not read, the game's Unlock decides"
                            } else {
                                ""
                            }
                        ),
                    );
                }
                // the next affordable row spends meanwhile
                continue;
            }
            // the game disabled Unlock at this experience (the plan's cost is an estimate; the
            // game's own cost modifiers are not read): wait until it has grown
            if let Some(failed) = state.doc_xp.get(&part_key).copied() {
                if xp < failed {
                    plan_manage::note(
                        state,
                        "doctrines",
                        format!(
                            "{doctrine}: Unlock was disabled; waits for {failed:.0} experience"
                        ),
                    );
                    continue;
                }
            }
            let mut args = json!({"doctrine": doctrine});
            if let Some(track) = track.filter(|t| !t.is_empty()) {
                args["track"] = json!(track);
            }
            // `replace`: swap what fills the slot; held back while the tool cannot do it
            let mut held = "";
            if entry["replace"] == json!(true) {
                if arg_built("hoi4_doctrine_adopt", "replace") {
                    args["replace"] = json!(true);
                } else {
                    held = " (replace not sent: swapping a chosen doctrine is not built yet, \
                            gap register doctrines.replace_doctrine)";
                }
            }
            let (ok, why) = state.act(tools, lease, "hoi4_doctrine_adopt", args, "dc")?;
            // done only on the tool's read-back (Verified from the doctrine system) or its typed
            // already_adopted; "already holds <another doctrine>" (grand_doctrine_set) is a refusal
            if ok || why.contains("already_adopted") {
                state.doc_xp.remove(&part_key);
                state.done.insert(part_key, now);
            } else {
                // The tool read the game's own price and the experience held: a shortfall is
                // experience after all, so the entry waits for that price and is not dropped.
                let priced = why
                    .split(" costs ")
                    .nth(1)
                    .and_then(|t| t.split_whitespace().next())
                    .and_then(|n| n.parse::<f64>().ok())
                    .filter(|_| why.contains(" short;") && why.contains("Unlock disabled"));
                // The tool's own shortfall refusal ("<held> ... held, about <N> needed"): a wait
                // for experience, never counted toward dropping the entry. It refuses below 75% of
                // N, so the entry comes back at that much.
                let needed = why
                    .strip_prefix("insufficient_experience")
                    .and_then(|t| t.split(" about ").nth(1))
                    .and_then(|t| t.split_whitespace().next())
                    .and_then(|n| n.parse::<f64>().ok());
                if let Some(n) = needed {
                    state.doc_xp.insert(part_key.clone(), (n * 0.75).max(xp));
                    plan_manage::note(
                        state,
                        "doctrines",
                        format!(
                            "{doctrine}: about {n:.0} experience needed ({xp:.0} held); waits for it"
                        ),
                    );
                } else if let Some(price) = priced {
                    state.doc_xp.insert(part_key.clone(), price.max(xp));
                    plan_manage::note(
                        state,
                        "doctrines",
                        format!(
                            "{doctrine}: the game prices it at {price:.0} experience ({xp:.0} held); \
                             waits for it"
                        ),
                    );
                } else if ["grand_doctrine_set", "track_occupied"]
                    .iter()
                    .any(|c| why.contains(c))
                {
                    // the slot is filled and this entry may not replace it (or replace is not
                    // built): never done, never dropped; it stops holding the queue
                    state.doc_refused.entry(part_key.clone()).or_insert(0);
                    plan_manage::note(
                        state,
                        "doctrines",
                        format!("{doctrine}: the slot is filled ({why}); the next entry may spend"),
                    );
                } else if why.contains("doctrine_unavailable")
                    || why.contains("doctrine_not_offered")
                    || why.contains("excluded_by_chosen")
                    || why.contains("subdoctrine_taken")
                    || why.contains("Unlock")
                {
                    // Refused a third time, or with twice the experience the entry costs: what
                    // the game wants is not experience (already adopted, another track, a
                    // prerequisite), so the entry is dropped and said, not retried all year
                    // (live: the same refusal four times in 285 days).
                    let n = state.doc_refused.entry(part_key.clone()).or_insert(0);
                    *n += 1;
                    if *n >= 3 || price.is_some_and(|c| xp >= 2.0 * c) {
                        let n = *n;
                        state.done.insert(part_key.clone(), now);
                        plan_manage::note(
                            state,
                            "doctrines",
                            format!(
                                "{doctrine}: Unlock refused {n} time(s), the last at {xp:.0} experience (cost {cost:.0}): \
                                 not experience; the entry is dropped (check the plan: adopted already, another track \
                                 or a prerequisite)"
                            ),
                        );
                    } else {
                        // tried again only once the experience has grown past this refusal
                        state.doc_xp.insert(part_key.clone(), xp.next_up());
                    }
                }
                state.skip(now, "doc", &part_key, 15 * DAY);
            }
            return Ok(Some(format!("doctrine {doctrine}: {ok} {why}{held}")));
        }
    }
    if let Some(step) = doctrine_fill(state, tools, plan, lease, now)? {
        return Ok(Some(step));
    }
    air_war_missions(state, tools, plan, lease, now)
}

#[cfg(test)]
mod owner_lane_tests {
    use super::*;
    use std::cell::RefCell;

    struct Game {
        calls: RefCell<Vec<(String, Value)>>,
        read: Value,
        refuse: Vec<String>,
    }
    impl Tools for Game {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls.borrow_mut().push((name.into(), args.clone()));
            if args.get("request_id").is_some() {
                if self
                    .refuse
                    .iter()
                    .any(|r| args["doctrine"].as_str() == Some(r.as_str()))
                {
                    return Err(crate::error::Error::new(
                        "invalid_target",
                        "the game refuses it",
                    ));
                }
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            Ok(if name == "hoi4_doctrines" {
                self.read.clone()
            } else {
                json!({})
            })
        }
    }
    fn adopted(g: &Game) -> Vec<String> {
        g.calls
            .borrow()
            .iter()
            .filter(|(n, a)| n == "hoi4_doctrine_adopt" && a.get("request_id").is_some())
            .map(|(_, a)| a["doctrine"].as_str().unwrap_or("").to_string())
            .collect()
    }
    fn read() -> Value {
        json!({"experience": {"army": {"value": 150.0}},
            "folders": [{"folder": "land", "grand_doctrine": {"id": "g"}, "experience": 150.0, "tracks": [
                {"track": "t", "subdoctrine": null, "available_subdoctrines": [
                    {"id": "a", "estimated_cost_after_reduction": 100.0},
                    {"id": "b", "estimated_cost_after_reduction": 60.0}]}]}]})
    }
    const NOW: GameHour = 60_787_800;

    #[test]
    fn with_no_plan_row_experience_buys_the_cheapest_doctrine_the_game_offers() {
        let g = Game {
            calls: RefCell::new(Vec::new()),
            read: read(),
            refuse: vec![],
        };
        let out = doctrine_fill(&mut State::default(), &g, &json!({}), "l", NOW)
            .unwrap()
            .unwrap();
        assert!(out.starts_with("doctrine fill land/t: b"), "{out}");
        assert_eq!(adopted(&g), vec!["b"]);
    }

    #[test]
    fn a_refused_doctrine_row_gets_a_substitute_and_is_never_sent_unchanged_again() {
        let g = Game {
            calls: RefCell::new(Vec::new()),
            read: read(),
            refuse: vec!["b".into()],
        };
        let plan = json!({"doctrine_defaults": {"land": ["b"]}});
        let mut state = State::default();
        doctrine_fill(&mut state, &g, &plan, "l", NOW).unwrap();
        // the next look: the named b is held (refused, its slot unchanged), the next offer a goes
        doctrine_fill(&mut state, &g, &plan, "l", NOW + DAY).unwrap();
        doctrine_fill(&mut state, &g, &plan, "l", NOW + 2 * DAY).unwrap();
        let sent = adopted(&g);
        assert_eq!(sent[..2], ["b".to_string(), "a".to_string()], "{sent:?}");
        assert_eq!(sent.iter().filter(|d| *d == "b").count(), 1, "{sent:?}");
    }
}
