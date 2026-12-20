//! THE OUTCOME OF AN ACT, READ FROM THE GAME (the focus lane's read-back). A completed focus is
//! not its effect: a pact focus whose partner refuses completes and makes no pact; a war-goal
//! focus whose event chain stops completes and makes no goal. The day a focus completes, what its
//! reward should change is asked of the game's own script (`hoi4_focus_available` `expects`:
//! the reward walked through the events it sends, `focus_rules::effects`); a change another
//! country decides is UNCERTAIN until read. From then on, a few times a game day, each expected
//! change is read with the plan's own predicates (diplomacy, war goals, state owners) until it is
//! seen or its scripted delay plus a day has passed. Then one `outcome` row (decision record,
//! feed): expected, observed, verdict, the plan rows that depended on it. A verdict other than
//! `as_expected`/`accepted` keeps each missing change as a fact (`Outcomes::missing`, the
//! `outcome:missing` shared row) and wakes, the same day, the lanes whose rows depended on it, with
//! a revision request to the planner carrying the facts. An unreadable change is UNKNOWN, named
//! in the row, and never counts as made.

use super::*;
use crate::plan_predicate::Truth;
use std::collections::{BTreeMap, BTreeSet};

/// Hours between two reads of the pending outcomes.
const READ_EVERY: GameHour = 6;

#[derive(Default)]
pub(super) struct Outcomes {
    /// The completed focuses at the last look (None: not looked yet; what was done before the run
    /// is not judged).
    seen: Option<BTreeSet<String>>,
    pending: Vec<Pending>,
    /// Expected changes that did not come: atom -> (act, verdict, game hour judged).
    pub(super) missing: BTreeMap<String, (String, String, GameHour)>,
    last_read: GameHour,
}

#[derive(Clone, Debug)]
struct Pending {
    act: String,
    /// (atom, decided_by, via)
    effects: Vec<(String, Option<String>, String)>,
    handed_to: Vec<String>,
    done_at: GameHour,
    due: GameHour,
}

/// The verdict on an act's expected changes, from what was read; None: wait (not due and not all
/// seen). Pure.
pub(super) fn verdict(
    effects: &[(String, Option<String>, String)],
    truths: &[Truth],
    handed: bool,
    due: bool,
) -> Option<&'static str> {
    let made = |t: &Truth| *t == Truth::True;
    let certain: Vec<&Truth> = effects
        .iter()
        .zip(truths)
        .filter(|(e, _)| e.1.is_none())
        .map(|(_, t)| t)
        .collect();
    let chosen: Vec<&Truth> = effects
        .iter()
        .zip(truths)
        .filter(|(e, _)| e.1.is_some())
        .map(|(_, t)| t)
        .collect();
    let certain_made = certain.iter().all(|t| made(t));
    if certain_made && (chosen.is_empty() || chosen.iter().any(|t| made(t))) {
        return Some(if chosen.is_empty() {
            "as_expected"
        } else {
            "accepted"
        });
    }
    if !due {
        return None;
    }
    if truths.contains(&Truth::Unknown) && !truths.iter().any(made) {
        return Some("unknown");
    }
    if !certain_made
        && certain.iter().any(|t| **t == Truth::False)
        && !chosen.iter().any(|t| made(t))
    {
        return Some(if chosen.is_empty() {
            "absent"
        } else {
            "refused"
        });
    }
    if !chosen.is_empty() && !chosen.iter().any(|t| made(t)) {
        return Some(if handed { "refused" } else { "absent" });
    }
    Some("partial")
}

/// The ids of the plan rows whose conditions name the focus done (`focus_completed:<key>` or
/// `focus_done:<key>`), with the plan section each lives in. Pure.
pub(super) fn dependants(plan: &Value, key: &str) -> Vec<(String, String)> {
    fn walk(v: &Value, section: &str, needles: &[String], out: &mut Vec<(String, String)>) {
        match v {
            Value::Object(o) => {
                let id = o.get("id").or_else(|| o.get("row")).and_then(Value::as_str);
                if let Some(id) = id {
                    let text = v.to_string();
                    if needles.iter().any(|n| text.contains(n.as_str())) {
                        if !out.iter().any(|(_, i)| i == id) {
                            out.push((section.to_string(), id.to_string()));
                        }
                        return;
                    }
                }
                for (k, x) in o {
                    if !k.starts_with('_') {
                        walk(x, section, needles, out);
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, section, needles, out)),
            _ => {}
        }
    }
    let needles = [
        format!("focus_completed:{key}\""),
        format!("focus_done:{key}\""),
    ];
    let mut out = Vec::new();
    for (section, v) in plan.as_object().into_iter().flatten() {
        if !section.starts_with('_') {
            walk(v, section, &needles, &mut out);
        }
    }
    out
}

fn pending_from(row: &Value, done_at: GameHour) -> Option<Pending> {
    let ex = &row["expects"];
    let effects: Vec<(String, Option<String>, String)> = ex["effects"]
        .as_array()?
        .iter()
        .filter_map(|e| {
            Some((
                e["atom"].as_str()?.to_string(),
                e["decided_by"].as_str().map(str::to_string),
                e["via"].as_str().unwrap_or("").to_string(),
            ))
        })
        .collect();
    if effects.is_empty() {
        return None;
    }
    let days = ex["days"].as_f64().unwrap_or(0.0).max(0.0);
    Some(Pending {
        act: format!("focus:{}", row["focus"].as_str()?),
        effects,
        handed_to: strings(ex, "handed_to"),
        done_at,
        due: done_at + ((days.ceil() as GameHour) + 1) * DAY,
    })
}

/// The focus lane's read-back: new completions get their expected changes, pending ones are read
/// and judged. Returns the rows written.
pub(super) fn outcome_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    completed: &[String],
    now: GameHour,
) -> Vec<Value> {
    let done: BTreeSet<String> = completed.iter().cloned().collect();
    let Some(seen) = state.stages.outcomes.seen.replace(done.clone()) else {
        return Vec::new();
    };
    let new: Vec<String> = done.difference(&seen).take(32).cloned().collect();
    if !new.is_empty() {
        if let Ok(reply) = tools.call("hoi4_focus_available", &json!({"focuses": new})) {
            for row in reply["focuses"].as_array().into_iter().flatten() {
                if let Some(p) = pending_from(row, now) {
                    state.stages.outcomes.pending.push(p);
                }
            }
        }
    }
    let o = &mut state.stages.outcomes;
    if o.pending.is_empty()
        || (now - o.last_read < READ_EVERY && o.pending.iter().all(|p| p.due > now))
    {
        return Vec::new();
    }
    o.last_read = now;
    let pending = std::mem::take(&mut o.pending);
    let mut ctx = crate::plan_predicate::Ctx::new(tools, now);
    let mut rows = Vec::new();
    for p in pending {
        let truths: Vec<Truth> = p
            .effects
            .iter()
            .map(|(a, _, _)| crate::plan_predicate::check(&json!(a), &mut ctx))
            .collect();
        let Some(word) = verdict(&p.effects, &truths, !p.handed_to.is_empty(), now >= p.due) else {
            state.stages.outcomes.pending.push(p);
            continue;
        };
        let key = p.act.trim_start_matches("focus:");
        let deps = dependants(plan, key);
        let observed: Map<String, Value> = p
            .effects
            .iter()
            .zip(&truths)
            .map(|((a, _, _), t)| (a.clone(), json!(format!("{t:?}").to_lowercase())))
            .collect();
        let good = matches!(word, "as_expected" | "accepted");
        let missing: Vec<String> = p
            .effects
            .iter()
            .zip(&truths)
            .filter(|(_, t)| **t != Truth::True)
            .map(|((a, _, _), _)| a.clone())
            .collect();
        let mut woken = Vec::new();
        if !good {
            for a in &missing {
                state
                    .stages
                    .outcomes
                    .missing
                    .insert(a.clone(), (p.act.clone(), word.to_string(), now));
            }
            // the lanes whose rows assumed the change decide again today
            let lanes: BTreeSet<&str> = deps.iter().map(|(s, _)| s.as_str()).collect();
            for lane in lanes {
                let why = format!(
                    "outcome {word}: {} did not make {}",
                    p.act,
                    missing.join(", ")
                );
                plan_manage::wake_nudge(state, lane);
                state.sched.slice.woken.insert(lane.to_string(), (now, why));
                woken.push(lane.to_string());
            }
        } else {
            for (a, _, _) in &p.effects {
                state.stages.outcomes.missing.remove(a);
            }
        }
        let row = json!({
            "kind": "outcome", "by": "lane:focus", "act": p.act, "verdict": word,
            "expected": p.effects.iter().map(|(a, d, v)| json!({"atom": a, "decided_by": d, "via": v})).collect::<Vec<_>>(),
            "observed": observed, "missing": missing, "handed_to": p.handed_to,
            "unknown": ctx.unknown(), "completed_hour": p.done_at, "due_hour": p.due, "hour": now,
            "depends": deps.iter().map(|(s, i)| json!({"section": s, "row": i})).collect::<Vec<_>>(),
            "woken": woken,
        });
        crate::watch::feed().note("act_outcome", !good, row.clone());
        if !good && !deps.is_empty() {
            if let Some(path) = state.stage.path.clone() {
                let reason = format!(
                    "{} completed but {} ({word}); rows that assumed it: {}",
                    p.act,
                    missing.join(", "),
                    deps.iter()
                        .map(|(_, i)| i.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                let _ = plan_stage::ask(&path, &reason);
            }
        }
        rows.push(row);
    }
    crate::owners::append_records(state.issues.run_dir(), &rows);
    rows
}

/// What stands around us, read once a game day (`world_step`): a field that could not be read is
/// None and keeps no comparison (UNKNOWN, named in the row).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct World {
    pub hour: GameHour,
    /// own non-aggression pact partners
    pub pacts: Option<BTreeSet<String>>,
    /// members of the own faction
    pub faction: Option<BTreeSet<String>>,
    /// every faction of the world: name -> members
    pub factions: Option<BTreeMap<String, BTreeSet<String>>>,
    /// (guarantor, guaranteed) of the world
    pub guarantees: Option<BTreeSet<(String, String)>>,
    /// the own active ideas (laws, national spirits, advisors)
    pub ideas: Option<BTreeSet<String>>,
    /// civilian factories the consumer goods take
    pub consumer_goods: Option<i64>,
}

fn tag_set(rows: Option<&Vec<Value>>, field: &str) -> Option<BTreeSet<String>> {
    rows.map(|r| {
        r.iter()
            .filter_map(|x| {
                let v = if field.is_empty() { x } else { &x[field] };
                v.as_str().or_else(|| v["tag"].as_str()).map(str::to_string)
            })
            .collect()
    })
}

/// The world as the diplomacy state and the economy detail read it (either may be missing).
pub(super) fn world_from(diplo: Option<&Value>, econ: Option<&Value>, hour: GameHour) -> World {
    let mut w = World {
        hour,
        ..Default::default()
    };
    if let Some(d) = diplo {
        w.pacts = tag_set(d["non_aggression_pacts"].as_array(), "with");
        w.faction = if d["faction"]["in_faction"] == json!(false) {
            Some(BTreeSet::new())
        } else {
            tag_set(d["faction"]["faction"]["members"].as_array(), "")
        };
        w.factions = d["world"]["factions"].as_array().map(|fs| {
            fs.iter()
                .filter_map(|f| {
                    Some((
                        f["name"].as_str()?.to_string(),
                        tag_set(f["members"].as_array(), "")?,
                    ))
                })
                .collect()
        });
        w.guarantees = d["world"]["guarantees"].as_array().map(|gs| {
            gs.iter()
                .filter_map(|g| {
                    Some((
                        g["guarantor"].as_str()?.to_string(),
                        g["guaranteed"].as_str()?.to_string(),
                    ))
                })
                .collect()
        });
    }
    if let Some(e) = econ {
        w.ideas = tag_set(e["active_ideas"].as_array(), "");
        w.consumer_goods = e["consumer_goods"]["taken_by_consumer_goods_raw"].as_i64();
    }
    w
}

/// The changes from one day's world to the next, each with the lane it wakes: (lane, change,
/// detail, touches a target of ours or our own faction). Pure.
pub(super) fn world_changes(
    before: &World,
    now: &World,
    targets: &BTreeSet<String>,
) -> Vec<(&'static str, &'static str, Value, bool)> {
    fn sets<'a, T: Ord + Clone>(
        a: &'a Option<BTreeSet<T>>,
        b: &'a Option<BTreeSet<T>>,
    ) -> Option<(Vec<T>, Vec<T>)> {
        let (a, b) = (a.as_ref()?, b.as_ref()?);
        Some((
            b.difference(a).cloned().collect(),
            a.difference(b).cloned().collect(),
        ))
    }
    let mut out = Vec::new();
    if let Some((got, lost)) = sets(&before.pacts, &now.pacts) {
        for t in got {
            out.push(("diplomacy", "pact_made", json!({"with": t}), true));
        }
        for t in lost {
            out.push(("diplomacy", "pact_ended", json!({"with": t}), true));
        }
    }
    if let Some((got, lost)) = sets(&before.faction, &now.faction) {
        for t in got {
            out.push((
                "diplomacy",
                "joined_our_faction",
                json!({"country": t}),
                true,
            ));
        }
        for t in lost {
            out.push(("diplomacy", "left_our_faction", json!({"country": t}), true));
        }
    }
    if let (Some(a), Some(b)) = (&before.factions, &now.factions) {
        for (name, members) in b {
            let old = a.get(name).cloned().unwrap_or_default();
            for t in members.difference(&old) {
                out.push((
                    "diplomacy",
                    "faction_joined",
                    json!({"faction": name, "country": t}),
                    targets.contains(t),
                ));
            }
            for t in old.difference(members) {
                out.push((
                    "diplomacy",
                    "faction_left",
                    json!({"faction": name, "country": t}),
                    targets.contains(t),
                ));
            }
        }
    }
    if let Some((got, lost)) = sets(&before.guarantees, &now.guarantees) {
        for (g, t) in got {
            let on_target = targets.contains(&t);
            out.push((
                "diplomacy",
                "guarantee_given",
                json!({"guarantor": g, "guaranteed": t, "our_target": on_target}),
                on_target,
            ));
        }
        for (g, t) in lost {
            let on_target = targets.contains(&t);
            out.push((
                "diplomacy",
                "guarantee_ended",
                json!({"guarantor": g, "guaranteed": t, "our_target": on_target}),
                on_target,
            ));
        }
    }
    if let Some((got, lost)) = sets(&before.ideas, &now.ideas) {
        for i in got {
            out.push(("politics", "idea_gained", json!({"idea": i}), true));
        }
        for i in lost {
            out.push(("politics", "idea_lost", json!({"idea": i}), true));
        }
    }
    if let (Some(a), Some(b)) = (before.consumer_goods, now.consumer_goods) {
        // a whole civilian factory moved to or from the consumer goods is a factory the
        // construction and the trade lanes count with
        if a != b {
            let d = json!({"from": a, "to": b, "civilian_factories": b - a});
            out.push(("construction", "consumer_goods_changed", d.clone(), true));
            out.push(("trade", "consumer_goods_changed", d, true));
        }
    }
    out
}

/// THE STANDING AWARENESS READ, once a game day: what changed around us that we did not order
/// (pacts, factions, guarantees on our declaration targets, our own ideas and national spirits,
/// the factories the consumer goods take), each a `world_change` row (decision record, feed) that
/// wakes the lane it concerns the same day. Wars begun and ended on us wake their lanes by the
/// cadence's own facts (`tick_cadence::WakeFacts`); capitulations are in the watch feed.
pub(super) fn world_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
) -> Vec<Value> {
    if state
        .stages
        .world
        .as_ref()
        .is_some_and(|w| w.hour.div_euclid(DAY) == now.div_euclid(DAY))
    {
        return Vec::new();
    }
    let diplo = tools.call("hoi4_diplomacy_state", &json!({})).ok();
    let econ = tools.call("hoi4_economy_detail", &json!({})).ok();
    let cur = world_from(diplo.as_ref(), econ.as_ref(), now);
    let unknown: Vec<&str> = [
        ("diplomacy", diplo.is_none()),
        ("economy_detail", econ.is_none()),
    ]
    .into_iter()
    .filter(|(_, none)| *none)
    .map(|(k, _)| k)
    .collect();
    let Some(before) = state.stages.world.clone() else {
        state.stages.world = Some(cur);
        return Vec::new();
    };
    let targets: BTreeSet<String> = plan["diplomacy"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| {
            r["action"]
                .as_str()
                .is_some_and(|a| a.starts_with("declare"))
        })
        .filter_map(|r| r["target"].as_str().map(str::to_string))
        .collect();
    // an unread field keeps yesterday's value: no change is made up from a failed read
    let keep = World {
        hour: now,
        pacts: cur.pacts.clone().or_else(|| before.pacts.clone()),
        faction: cur.faction.clone().or_else(|| before.faction.clone()),
        factions: cur.factions.clone().or_else(|| before.factions.clone()),
        guarantees: cur.guarantees.clone().or_else(|| before.guarantees.clone()),
        ideas: cur.ideas.clone().or_else(|| before.ideas.clone()),
        consumer_goods: cur.consumer_goods.or(before.consumer_goods),
    };
    state.stages.world = Some(keep);
    let changes = world_changes(&before, &cur, &targets);
    let mut rows = Vec::new();
    for (lane, change, detail, ours) in changes {
        let why = format!("world change {change}: {detail}");
        plan_manage::wake_nudge(state, lane);
        state.sched.slice.woken.insert(lane.to_string(), (now, why));
        let row = json!({"kind": "world_change", "by": "lane:focus", "change": change, "detail": detail,
            "wakes": lane, "ours": ours, "hour": now, "unknown": unknown});
        crate::watch::feed().note("world_change", ours, row.clone());
        rows.push(row);
    }
    if rows.is_empty() && !unknown.is_empty() {
        rows.push(
            json!({"kind": "world_change", "by": "lane:focus", "change": "unread", "hour": now,
            "unknown": unknown}),
        );
    }
    crate::owners::append_records(state.issues.run_dir(), &rows);
    rows
}

/// The act and verdict that left `atom` missing, when one did (for the lanes that wait on it).
pub(crate) fn expected_but_missing<'a>(
    state: &'a State,
    atom: &str,
) -> Option<&'a (String, String, GameHour)> {
    state.stages.outcomes.missing.get(atom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eff(a: &str, by: Option<&str>) -> (String, Option<String>, String) {
        (a.to_string(), by.map(str::to_string), "x".into())
    }

    #[test]
    fn a_pact_the_partner_refuses_is_refused_once_due_and_waits_before() {
        let e = [eff("nap_with:AAA", Some("AAA"))];
        assert_eq!(verdict(&e, &[Truth::False], true, false), None);
        assert_eq!(verdict(&e, &[Truth::False], true, true), Some("refused"));
        assert_eq!(verdict(&e, &[Truth::True], true, false), Some("accepted"));
        assert_eq!(verdict(&e, &[Truth::Unknown], true, true), Some("unknown"));
    }

    #[test]
    fn a_war_goal_focus_without_its_goal_is_absent_and_names_its_dependants() {
        let e = [eff("wargoal_against:BBB", None)];
        assert_eq!(verdict(&e, &[Truth::False], false, true), Some("absent"));
        assert_eq!(
            verdict(&e, &[Truth::True], false, false),
            Some("as_expected")
        );
        let plan = json!({"diplomacy": [{"id": "d1", "action": "declare",
            "when": {"all": ["focus_completed:F_goal", "wargoal_against:BBB"]}},
            {"id": "d2", "when": "focus_completed:F_goal_other"}],
            "_route_meta": {"match": [{"row": "d1", "when": "focus_completed:F_goal"}]}});
        assert_eq!(
            dependants(&plan, "F_goal"),
            [("diplomacy".to_string(), "d1".to_string())]
        );
    }

    struct Fake(std::cell::RefCell<std::collections::HashMap<&'static str, Value>>);
    impl Tools for Fake {
        fn call(&self, name: &str, _args: &Value) -> Result<Value> {
            self.0
                .borrow()
                .get(name)
                .cloned()
                .ok_or_else(|| crate::error::Error::new("unreadable", "no reply"))
        }
    }

    #[test]
    fn a_pact_focus_whose_partner_refuses_yields_refused_and_wakes_its_dependants_the_same_day() {
        let tools = Fake(Default::default());
        tools.0.borrow_mut().insert("hoi4_focus_available", json!({"focuses": [{"focus": "F_pact",
            "expects": {"uncertain": true, "handed_to": ["AAA"], "days": 1.0,
                "effects": [{"atom": "nap_with:AAA", "decided_by": "AAA", "via": "event e.2 option 1"}]}}]}));
        tools.0.borrow_mut().insert(
            "hoi4_diplomacy_state",
            json!({"player": {"tag": "PLR"},
            "non_aggression_pacts": [], "own_war_goals": []}),
        );
        let plan = json!({"diplomacy": [{"id": "d1", "action": "declare", "target": "BBB",
            "when": {"all": ["focus_completed:F_pact", "date >= 1939.9.1"]}}]});
        let mut state = State::default();
        let t0 = 1000 * DAY;
        assert!(outcome_step(&mut state, &tools, &plan, &[], t0).is_empty());
        // completed: expected changes asked of the script, not yet due
        assert!(outcome_step(&mut state, &tools, &plan, &["F_pact".into()], t0 + 1).is_empty());
        assert!(outcome_step(&mut state, &tools, &plan, &["F_pact".into()], t0 + DAY).is_empty());
        let rows = outcome_step(
            &mut state,
            &tools,
            &plan,
            &["F_pact".into()],
            t0 + 2 * DAY + 1,
        );
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0]["verdict"], "refused");
        assert_eq!(rows[0]["missing"], json!(["nap_with:AAA"]));
        assert_eq!(rows[0]["depends"][0]["row"], "d1");
        assert_eq!(rows[0]["woken"], json!(["diplomacy"]));
        assert!(state.sched.slice.woken.contains_key("diplomacy"));
        assert_eq!(
            expected_but_missing(&state, "nap_with:AAA").map(|m| m.1.as_str()),
            Some("refused")
        );
    }

    #[test]
    fn a_war_goal_focus_without_a_goal_is_detected_within_a_day() {
        let tools = Fake(Default::default());
        tools.0.borrow_mut().insert("hoi4_focus_available", json!({"focuses": [{"focus": "F_goal",
            "expects": {"uncertain": false, "handed_to": [], "days": 0.0,
                "effects": [{"atom": "wargoal_against:BBB", "decided_by": null, "via": "reward"}]}}]}));
        tools.0.borrow_mut().insert(
            "hoi4_diplomacy_state",
            json!({"player": {"tag": "PLR"},
            "non_aggression_pacts": [], "own_war_goals": []}),
        );
        let mut state = State::default();
        let t0 = 1000 * DAY;
        outcome_step(&mut state, &tools, &json!({}), &[], t0);
        outcome_step(&mut state, &tools, &json!({}), &["F_goal".into()], t0);
        let rows = outcome_step(&mut state, &tools, &json!({}), &["F_goal".into()], t0 + DAY);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["verdict"], "absent");
        assert_eq!(rows[0]["observed"]["wargoal_against:BBB"], "false");
    }

    #[test]
    fn an_events_effect_on_the_consumer_goods_or_an_idea_wakes_its_lane() {
        let tools = Fake(Default::default());
        let econ = |cg: i64, ideas: Value| json!({"active_ideas": ideas, "consumer_goods": {"taken_by_consumer_goods_raw": cg}});
        tools
            .0
            .borrow_mut()
            .insert("hoi4_economy_detail", econ(10, json!(["law_a"])));
        let mut state = State::default();
        let t0 = 1000 * DAY;
        assert!(world_step(&mut state, &tools, &json!({}), t0).is_empty());
        tools.0.borrow_mut().insert(
            "hoi4_economy_detail",
            econ(70, json!(["law_a", "spirit_b"])),
        );
        // the same day: not read again
        assert!(world_step(&mut state, &tools, &json!({}), t0 + 5).is_empty());
        let rows = world_step(&mut state, &tools, &json!({}), t0 + DAY);
        let changes: Vec<(&str, &str)> = rows
            .iter()
            .map(|r| {
                (
                    r["change"].as_str().unwrap(),
                    r["wakes"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert!(
            changes.contains(&("idea_gained", "politics")),
            "{changes:?}"
        );
        assert!(
            changes.contains(&("consumer_goods_changed", "construction")),
            "{changes:?}"
        );
        assert!(state.sched.slice.woken.contains_key("construction"));
        assert_eq!(rows[0]["unknown"], json!(["diplomacy"]));
    }

    #[test]
    fn a_guarantee_on_a_declaration_target_is_ours_and_an_unread_field_makes_no_change() {
        let w = |g: Option<&[(&str, &str)]>| World {
            guarantees: g.map(|g| {
                g.iter()
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .collect()
            }),
            ..Default::default()
        };
        let targets: BTreeSet<String> = ["BBB".to_string()].into();
        let c = world_changes(&w(Some(&[])), &w(Some(&[("CCC", "BBB")])), &targets);
        assert_eq!(c.len(), 1);
        assert_eq!(
            (c[0].0, c[0].1, c[0].3),
            ("diplomacy", "guarantee_given", true)
        );
        assert!(world_changes(&w(Some(&[("CCC", "BBB")])), &w(None), &targets).is_empty());
    }
}
