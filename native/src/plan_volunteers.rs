//! Volunteers and the attaché as a standing opportunity rule (plan key `volunteers`; engineer 118).
//!
//! The plan's rows name the war to help (`target`), the army sent (formations not needed by an operation inside the
//! recall lock) and the window as predicates (`when` to send, `until` to recall: the strategist computes the dates from
//! the defines with scripts/hoi4facts/volunteers.py: send no later than the first own war minus the arrival recall lock
//! and the transfer days, recall from the first own war minus the army's recall days and a margin). The rule never reads a war the player could not see: it presses the diplomacy
//! view's own action through `hoi4_diplomacy_act` (send_volunteers, recall_volunteers, send_attache) and the game's own legality answers (a war not started, the cap, the
//! divisions-required floor, an ideology gate and the recall lock all refuse with nothing posted). Weekly retries; the
//! rule sets decide (`volunteers`, `attaches`: allowed in FAIR on the agent's own initiative, owner 28 Nov).
use serde_json::{json, Value};

use super::{list, strings, text, GameHour, State, Tools, DAY};
use crate::error::Result;

/// How long to wait before pressing again after an error code from the tool: a refusal by the game is retried next
/// week (the war may start, the lock may end); a missing family or route waits a month (the run's backend decides).
pub(super) fn retry_after(code: &str) -> GameHour {
    match code {
        "volunteers_unvalidated" | "in_process_unavailable" | "unknown_tool" => 30 * DAY,
        _ => 7 * DAY,
    }
}

/// A request id the server accepts (launch/macos/journal.rs valid_id: 1-96 bytes of ASCII
/// letters, digits and `-_.:`): each part is slugged (spaces, umlauts, punctuation -> `_`) and
/// joined with `-`; a long id keeps its last part (the game hour that makes it unique).
/// Live d231a: 'vol-send-vol_spain_land-Legion Condor-60764272' was refused 16 times.
pub(super) fn rid(parts: &[&str]) -> String {
    let slug = |p: &str| -> String {
        p.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "-_.:".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    let mut out: Vec<String> = parts.iter().map(|p| slug(p)).collect();
    if out.iter().all(|p| p.is_empty()) {
        out = vec!["vol".into()];
    }
    let id = out.join("-");
    if id.len() <= 96 {
        return id;
    }
    let tail = out.last().cloned().unwrap_or_default();
    let tail = &tail[tail.len().saturating_sub(40)..];
    format!("{}-{tail}", &id[..95 - tail.len()])
}

/// A refusal that can never succeed unchanged (the request itself is wrong): the action is
/// stopped and logged once as a tool fault, never retried on a timer (live d231a: an invalid
/// request id sent 16 times, every ~8 days).
pub(super) fn tool_fault(code: &str) -> bool {
    matches!(code, "invalid_arguments" | "invalid_request")
}

/// builder 271: a refusal that posted nothing (the module's or the server's own refusal before any
/// post, or the game's check): the request can be changed and sent again at once without a
/// second post. pr6a: `action_unconfirmed ... cause=in_process_refused: the module did not post`.
pub(super) fn nothing_posted(e: &crate::error::Error) -> bool {
    tool_fault(e.code)
        || matches!(
            e.code,
            "in_process_refused" | "refused_by_game" | "in_process_unavailable"
        )
        || e.message.contains("cause=in_process_refused")
        || e.message.contains("the module did not post")
}

const SENT: &str = "volunteers_sent";
const DONE: &str = "volunteers_done";
const FOREVER: GameHour = 1_000_000 * DAY;

/// The lane step (plan_affairs LANES `volunteers`): the plan's rows.
pub(super) fn volunteers_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !plan["volunteers"].is_array() {
        return Ok(None);
    }
    rows_step(state, tools, plan, lease, now)
}

/// The plan family's row form: `volunteers: [{"id","target","kind":"land"|"air"|"attache","army"?,"side"?,"when"?,"until"?}]`.
/// A land row sends `army` to `target` while `when` holds and `until` does not, once, and recalls it once `until`
/// holds; an attache row sends the attaché once `when` holds; an air row is a rebase (hoi4_air_rebase), not this rule:
/// it is noted. Each row is done once per `id`; refusals by the game wait a week.
///
/// engineer 145: `side` (optional: "ours", an ideology key of common/ideologies, or a list of them in preference)
/// names the side of `target`'s civil war the row helps, resolved from the game: `target` itself or a country created
/// in the game (written `?<index>`) at war with it, whose ruling ideology comes first in the list ("ours" = the
/// player's own); a tie goes to the side with more states. In 1.20.1 with La Resistance the original SPR is the
/// Nationalists (ruling party neutrality) and the Republic a created country, so a plan names the Republic only this
/// way. The side found when the row is first sent stays for its recall. A land send goes one group per call (the
/// game's cap): the rest the receipt names go in the next calls; the recall names the divisions that left. An attaché
/// the receiver's AI refuses for its opinion of us (`opinion_gate` in the refusal, the threshold from the game's
/// defines) first improves relations with it (hoi4_diplomacy_act improve_relations) and asks again weekly; the
/// improvement started for it is stopped once the attaché is accepted.
fn rows_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if state.skipped(now, "volunteers", "x") {
        return Ok(None);
    }
    state.skip(now, "volunteers", "x", DAY);
    let rules = crate::fair_guard::Run::from_plan(plan);
    let mut notes = Vec::new();
    let mut world: Option<Value> = None;
    for row in list(plan, "volunteers") {
        let id = text(&row["id"]).to_string();
        let base = text(&row["target"]).to_string();
        let kind = text(&row["kind"]);
        // engineer 231: a recalled force is given back once home: its armies merge into the armies they were raised
        // from, so their generals and the field marshal are free for the plan's own formations (no reassignment)
        if kind == "land"
            && row["form"].is_object()
            && state.done.contains_key(&format!("volrecalled:{id}"))
            && !state.done.contains_key(&format!("volreleased:{id}"))
        {
            if let Some(step) = release(state, tools, row, &id, lease, now, &mut notes)? {
                return Ok(Some(step));
            }
            continue;
        }
        if id.is_empty() || base.is_empty() || state.skipped(now, DONE, &id) {
            continue;
        }
        let holds = |state: &mut State, p: &Value| {
            p.is_null() || super::judge(state, tools, p, now) == crate::plan_predicate::Truth::True
        };
        let ended = !row["until"].is_null() && holds(state, &row["until"]);
        let sent = state.skipped(now, SENT, &id);
        if kind == "air" {
            // builder 234: a rebase of our best wings to the helped country's air base, their
            // missions there, the move forward and home (plan_air_volunteers.rs)
            if let Some(step) = super::plan_air_volunteers::air_row(
                state, tools, plan, row, &id, &base, ended, lease, now, &mut notes,
            )? {
                return Ok(Some(step));
            }
            continue;
        }
        // a force row checks its own weekly retry at the send (raising and leading go on meanwhile)
        let form = kind == "land" && row["form"].is_object();
        if !matches!(kind, "land" | "attache")
            || (!form && state.skipped(now, "volunteers_try", &id))
        {
            continue;
        }
        // the side helped: fixed once sent, else resolved from the game's countries now
        let tag = match state.manage.volunteer_side.get(&id) {
            Some(t) => t.clone(),
            None if row["side"].is_null() => base.clone(),
            None => {
                if world.is_none() {
                    world = Some(countries(tools));
                }
                let prefs = side_prefs(&row["side"]);
                match pick_side(&base, &prefs, world.as_ref().unwrap_or(&Value::Null)) {
                    Some(t) => t,
                    // the force is raised and led before the civil war has its sides; it is sent once one is found
                    None if form => String::new(),
                    None => {
                        notes.push(format!(
                            "{id}: no side of {base}'s civil war rules by {} yet",
                            prefs.join("/")
                        ));
                        continue;
                    }
                }
            }
        };
        // engineer 231: a land row with `form` raises its own force (armies of the plan's templates, each under the
        // general chosen once, an army group under the field marshal), sends each army, then fights it abroad on the
        // host's war through the war step itself (builder 241); the recall below stays as it was
        if form {
            if !rules.allows("volunteers") {
                continue;
            }
            if let Some(step) = force_step(
                state, tools, plan, row, &id, &tag, ended, lease, now, &mut notes,
            )? {
                return Ok(Some(step));
            }
            if !(sent && ended) {
                continue;
            }
        }
        let (key, args) = match kind {
            "land" => {
                let army = match text(&row["army"]) {
                    "" => form_armies(row).first().cloned().unwrap_or_default(),
                    a => a.to_string(),
                };
                if army.is_empty() {
                    notes.push(format!(
                        "{id}: a land row needs `army` (the hoi4_armies name)"
                    ));
                    continue;
                }
                if !rules.allows("volunteers") {
                    continue;
                }
                let rest = state
                    .manage
                    .volunteer_rest
                    .get(&id)
                    .cloned()
                    .unwrap_or_default();
                let sent_ids = sent_ids(state, &id);
                if sent && ended {
                    // the volunteers stand in the receiver's list, in no army of ours: named by id
                    if sent_ids.is_empty() {
                        ("recall_volunteers", json!({"army": army}))
                    } else {
                        ("recall_volunteers", json!({"division_ids": sent_ids}))
                    }
                } else if sent && !ended && !rest.is_empty() {
                    (
                        "send_volunteers",
                        json!({"army": army, "division_ids": rest}),
                    )
                } else if !sent && !ended && holds(state, &row["when"]) {
                    ("send_volunteers", json!({"army": army}))
                } else {
                    continue;
                }
            }
            _ => {
                if sent || ended || !rules.allows("attaches") || !holds(state, &row["when"]) {
                    continue;
                }
                ("send_attache", json!({}))
            }
        };
        let mut args = args;
        args["action"] = json!(key);
        args["country"] = json!(tag);
        args["request_id"] = json!(rid(&["vol", key, &id, &now.to_string()]));
        args["lease_token"] = json!(lease);
        let reply = tools.call("hoi4_diplomacy_act", &args);
        // a recall posted by the module has no read-back yet (volunteers abroad): unconfirmed is its answer
        let reply = match reply {
            Err(e) if key == "recall_volunteers" && e.code == "action_unconfirmed" => Ok(json!({})),
            other => other,
        };
        match reply {
            Ok(body) => {
                let detail = &body["receipt"]["detail"];
                if !row["side"].is_null() {
                    state.manage.volunteer_side.insert(id.clone(), tag.clone());
                }
                match key {
                    "recall_volunteers" => {
                        state.skip(now, DONE, &id, FOREVER);
                        state.manage.volunteer_rest.remove(&id);
                        // engineer 231: the force is the plan's ordinary armies again once home
                        state.done.insert(format!("volrecalled:{id}"), now);
                    }
                    "send_attache" => {
                        state.skip(now, DONE, &id, FOREVER);
                        // only an improvement this rule started is stopped ("~TAG": one that ran already)
                        state.manage.attache_improving.remove(&format!("~{tag}"));
                        if state.manage.attache_improving.remove(&tag) {
                            stop_improving(tools, &tag, lease, now);
                        }
                    }
                    _ => {
                        let mut gone = state
                            .manage
                            .volunteer_sent
                            .get(&id)
                            .cloned()
                            .unwrap_or_default();
                        gone.extend(strs(&detail["sent"]));
                        state.manage.volunteer_sent.insert(id.clone(), gone);
                        let rest = strs(&detail["not_sent"]);
                        if rest.is_empty() {
                            state.manage.volunteer_rest.remove(&id);
                        } else {
                            state.manage.volunteer_rest.insert(id.clone(), rest);
                        }
                    }
                }
                state.skip(now, SENT, &id, FOREVER);
                super::plan_manage::note(state, "volunteers", format!("{key} {id} -> {tag}"));
                return Ok(Some(format!("volunteers: {key} {id} to {tag}")));
            }
            Err(e) => {
                // the rest of a send the cap no longer takes: the game's check said so, the send is over
                if key == "send_volunteers" && sent && e.code == "refused_by_game" {
                    state.manage.volunteer_rest.remove(&id);
                    notes.push(format!(
                        "{id}: the rest stays home (the game's cap is full)"
                    ));
                    continue;
                }
                if tool_fault(e.code) {
                    state.skip(now, DONE, &id, FOREVER);
                    state.done.insert(format!("volfault:{id}:{key}"), now);
                    let line = format!(
                        "volunteers {id}: {key} STOPPED, tool fault {} ({}): the request is wrong, not the game; never retried",
                        e.code, e.message
                    );
                    super::plan_manage::note(state, "volunteers_fault", line.clone());
                    return Ok(Some(line));
                }
                state.skip(now, "volunteers_try", &id, retry_after(e.code));
                if key == "send_attache"
                    && e.code == "ai_would_refuse"
                    && e.message.contains("opinion_gate")
                    && !state.manage.attache_improving.contains(&tag)
                    && !state.manage.attache_improving.contains(&format!("~{tag}"))
                {
                    match improve_relations(tools, &tag, lease, now) {
                        Ok(()) => {
                            state.manage.attache_improving.insert(tag.clone());
                            let why = gate_text(&e.message);
                            super::plan_manage::note(
                                state,
                                "volunteers",
                                format!("{id}: improving relations with {tag} first ({why})"),
                            );
                            return Ok(Some(format!(
                                "volunteers: improve_relations with {tag} for the attaché {id}"
                            )));
                        }
                        Err(e2) if e2.code == "nothing_to_change" => {
                            // relations with it improve already (another rule or the player): not ours to stop
                            state.manage.attache_improving.insert(format!("~{tag}"));
                        }
                        Err(e2) => notes.push(format!(
                            "{id}: improve_relations with {tag}: {} ({})",
                            e2.code, e2.message
                        )),
                    }
                }
                notes.push(format!("{key} {id}: {} ({})", e.code, e.message));
            }
        }
    }
    if !notes.is_empty() {
        super::plan_manage::note(state, "volunteers", notes.join("; "));
    }
    Ok(None)
}

/// builder 241: whether an air row of the plan follows land row `id` (its `after`): the land send then asks for air.
fn air_follows(plan: &Value, id: &str) -> bool {
    list(plan, "volunteers")
        .iter()
        .any(|r| text(&r["kind"]) == "air" && text(&r["after"]) == id && r["air"].is_object())
}

/// builder 241: the state the force of land row `id` attacks now (the war step's target of its first army that has
/// one): where its air volunteers fly their missions (air support of the force).
pub(super) fn force_target(state: &State, plan: &Value, id: &str) -> Option<i64> {
    let row = list(plan, "volunteers")
        .iter()
        .find(|r| text(&r["id"]) == id)?;
    form_armies(row)
        .iter()
        .find_map(|a| state.war_assign.get(a).map(|t| i64::from(*t)))
}

/// engineer 231: the names of the armies a land row's `form` raises, in order.
fn form_armies(row: &Value) -> Vec<String> {
    list(&row["form"], "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .filter(|a| !a.is_empty())
        .collect()
}

/// engineer 231: the army group a land row's `form` puts its armies in (two or more armies).
fn form_group(row: &Value) -> Option<String> {
    let g = text(&row["form"]["group"]["name"]);
    (!g.is_empty() && form_armies(row).len() >= 2).then(|| g.to_string())
}

/// engineer 231: the division ids a row sent (memory, else the persisted done-memory `volid:<row>:<id>`).
fn sent_ids(state: &State, id: &str) -> Vec<String> {
    if let Some(v) = state
        .manage
        .volunteer_sent
        .get(id)
        .filter(|v| !v.is_empty())
    {
        return v.clone();
    }
    let prefix = format!("volid:{id}:");
    let mut v: Vec<String> = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix(&prefix).map(str::to_string))
        .collect();
    v.sort();
    v
}

/// engineer 231: the armies and the army group of the plan's volunteer forces are theirs alone from the plan's start to
/// the recall: the layout, gather, merge, exercise and war steps neither see nor order them (the operations' own
/// ownership map, refreshed each tick; called right after it). The force's own step orders them (op_acting).
pub(super) fn own(state: &mut State, plan: &Value) {
    for row in list(plan, "volunteers") {
        let id = text(&row["id"]);
        if id.is_empty()
            || !row["form"].is_object()
            || state.done.contains_key(&format!("volreleased:{id}"))
        {
            continue;
        }
        let owner = format!("volunteers:{id}");
        for a in form_armies(row).into_iter().chain(form_group(row)) {
            state.op_owned.entry(a).or_insert_with(|| owner.clone());
        }
    }
}

/// seat 299 (live1206, 12:46): the armies of ours that stand abroad as volunteers, by the
/// done-memory alone (sent: `volsent:<row>:<army>`, and the row not recalled), with the row that
/// sent them. It holds whatever the plan says now: when the plan released the force (its row
/// without `form`), the home lanes reached the legions in the same second (mg merged Legion Condor
/// into Legion Condor II, so moved one toward state 64 in Germany).
pub(super) fn abroad_armies(state: &State) -> std::collections::HashMap<String, String> {
    state
        .done
        .keys()
        .filter_map(|k| {
            let mut parts = k.strip_prefix("volsent:")?.splitn(2, ':');
            let (id, army) = (parts.next()?, parts.next()?);
            (!army.is_empty() && !state.done.contains_key(&format!("volrecalled:{id}")))
                .then(|| (army.to_string(), id.to_string()))
        })
        .collect()
}

/// The one test every home lane meets (State::act, for any order not given by the force's own
/// step): Some(refusal) for an order that would take, move, merge, split, group, exercise or
/// re-lead an army standing abroad. Orders from outside the executor are not held here.
pub(super) fn guard_abroad(
    abroad: &std::collections::HashMap<String, String>,
    tool: &str,
    args: &Value,
) -> Option<String> {
    if abroad.is_empty() {
        return None;
    }
    let refuse = |name: &str| {
        abroad.get(name).map(|id| {
            format!(
                "army_abroad: {name} stands abroad with volunteers {id}; no home step orders it \
                 (merge, move, split, group, exercise, commander)"
            )
        })
    };
    match tool {
        "hoi4_army_merge" => {
            refuse(text(&args["source"])).or_else(|| refuse(text(&args["target"])))
        }
        "hoi4_army_detach" | "hoi4_army_split" => refuse(text(&args["army"])),
        "hoi4_army_group_create" | "hoi4_army_exercise" => {
            strings(args, "armies").iter().find_map(|a| refuse(a))
        }
        "hoi4_army_commander" if args["reassign"] == json!(true) => refuse(text(&args["army"])),
        t if super::plan_operation::LAND_ORDERS.contains(&t) => refuse(text(&args["army"])),
        _ => None,
    }
}

/// The game hour a key of the done-memory was set (None: never).
fn done_at(state: &State, key: &str) -> Option<GameHour> {
    state.done.get(key).copied()
}

/// One order to an army the volunteers own (the operations' guard lets the owner through).
fn own_act(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    name: &str,
    args: Value,
) -> Result<(bool, String)> {
    let was = state.op_acting;
    state.op_acting = true;
    let r = state.act(tools, lease, name, args, "vol");
    state.op_acting = was;
    r
}

/// The general a force's army (or army group) gets: the first of the plan's `prefer` list the game offers now (not
/// leading another army or group, his army role visible), with the plan's reasons; None while none is free.
fn choose_leader(
    state: &mut State,
    tools: &dyn Tools,
    prefer: &[String],
    for_army: &str,
    now: GameHour,
) -> Option<(String, String)> {
    let read = tools.call("hoi4_commanders", &json!({})).ok()?;
    let rows = list(&read, "commanders");
    let mut passed = Vec::new();
    for want in prefer {
        // builder 285b (pr9b 12.29): a general who leads another army of a force abroad reads as
        // unassigned (Paulus led Legion Condor in Spain); he is the force's, not free. A general
        // whose assignment to this army did not apply is not asked again (choose once)
        if let Some(other) = state
            .done
            .keys()
            .find_map(|k| k.strip_prefix(&format!("volled:{want}:")))
            .filter(|a| *a != for_army)
        {
            passed.push(format!("{want}: leads {other} (the force's)"));
            continue;
        }
        if state
            .done
            .contains_key(&format!("volnot:{for_army}:{want}"))
        {
            passed.push(format!(
                "{want}: his assignment to {for_army} did not apply"
            ));
            continue;
        }
        let Some(c) = rows.iter().find(|c| text(&c["name"]) == want.as_str()) else {
            passed.push(format!("{want}: not in the roster"));
            continue;
        };
        let taken = c["assigned_to"]["name"]
            .as_str()
            .is_some_and(|n| n != for_army);
        if taken {
            passed.push(format!("{want}: leads {}", text(&c["assigned_to"]["name"])));
            continue;
        }
        if !super::plan_formations::role_visible(state, tools, c, now) {
            passed.push(format!(
                "{want}: his army role is hidden until {}",
                c["visible_when"]
            ));
            continue;
        }
        return Some((want.clone(), passed.join("; ")));
    }
    None
}

/// engineer 231: the force of a land row with `form`, one action a step:
/// 1. RAISE each army of `form.armies` that stands nowhere yet: `form.divisions` divisions (per army) of the
///    `form.templates` (in that order) detached from the home armies no operation owns, renamed to the plan's name;
/// 2. its GENERAL once: the first of the army's `general` list free now (chosen once and kept: no churn; the plan says
///    why in `form.why`);
/// 3. two or more armies: one ARMY GROUP named `form.group.name` under the first free `form.group.field_marshal`
///    (promoted first when `promote` and he is no field marshal yet: PROMOTE_LEADER_CP_COST);
/// 4. SEND each army while `when` holds and the host is at war (one army a call, the game's own check decides);
/// 5. FIGHT: once arrived (the transfer days past), every army of the force is driven by the war step itself in the
///    host's war (plan_run.rs war_abroad, builder 241): its front and offensive, the planning wait, the execute,
///    rests and recovery, pockets, stalls and encirclements, as any army of ours at war; the army group the game took
///    apart on arrival is formed again under its field marshal (at most FM_TRIES tries each).
#[allow(clippy::too_many_arguments)]
fn force_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    row: &Value,
    id: &str,
    tag: &str,
    ended: bool,
    lease: &str,
    now: GameHour,
    notes: &mut Vec<String>,
) -> Result<Option<String>> {
    if ended || state.skipped(now, "volforce", id) {
        return Ok(None);
    }
    let form = &row["form"];
    let prepare = if form["prepare"].is_null() {
        &row["when"]
    } else {
        &form["prepare"]
    };
    if !prepare.is_null()
        && super::judge(state, tools, prepare, now) != crate::plan_predicate::Truth::True
    {
        return Ok(None);
    }
    let names = form_armies(row);
    if names.is_empty() {
        notes.push(format!("{id}: form.armies names no army"));
        return Ok(None);
    }
    let abroad = sent_ids(state, id);
    let mut q = json!({"threat": false});
    if !abroad.is_empty() {
        q["abroad"] = json!(abroad);
    }
    let roster = tools.call("hoi4_armies", &q)?;
    let row_of = |n: &str| -> Option<Value> {
        list(&roster, "armies")
            .iter()
            .find(|a| text(&a["army"]) == n)
            .cloned()
    };
    let sent_army = |state: &State, n: &str| state.done.contains_key(&format!("volsent:{id}:{n}"));
    // 1. raise
    for (k, n) in names.iter().enumerate() {
        if sent_army(state, n) || row_of(n).is_some() {
            continue;
        }
        if state.skipped(now, "volraise", n) {
            return Ok(None);
        }
        return raise(state, tools, row, n, k, &roster, lease, now).map(Some);
    }
    // 2. each army's general, once. builder 285b: the force's led armies first, so a general
    // already leading one of them is never chosen for another
    for n in &names {
        if let Some(h) = row_of(n).and_then(|a| a["commander"].as_str().map(str::to_string)) {
            state.done.entry(format!("volled:{h}:{n}")).or_insert(now);
        }
    }
    for (k, n) in names.iter().enumerate() {
        let key = format!("volgen:{n}");
        if state.done.contains_key(&key) || state.skipped(now, "volgen", n) {
            continue;
        }
        let prefer = strings(&list(form, "armies")[k], "general");
        let have = row_of(n).and_then(|a| a["commander"].as_str().map(str::to_string));
        if let Some(h) = &have {
            // builder 285b (pr9b): an army that has a general keeps him (chosen once, no churn):
            // the plan's list chooses for an army without one. pr9b replaced Kleist (put there
            // by the player) with Paulus, which took Paulus off Legion Condor
            state.done.insert(key, now);
            state.done.insert(format!("volled:{h}:{n}"), now);
            if !prefer.is_empty() && !prefer.contains(h) {
                let line = format!(
                    "volunteers {id}: {n} keeps its general {h} (not in the plan's list {prefer:?}; a led army is not re-led)"
                );
                super::plan_manage::note(state, "volunteers_force", line);
            }
            continue;
        }
        if prefer.is_empty() || sent_army(state, n) {
            continue;
        }
        let Some((general, passed)) = choose_leader(state, tools, &prefer, n, now) else {
            state.skip(now, "volgen", n, 7 * DAY);
            notes.push(format!(
                "{id}: no general of {prefer:?} is free for {n} (asked again in a week)"
            ));
            continue;
        };
        let (ok, why) = own_act(
            state,
            tools,
            lease,
            "hoi4_army_commander",
            json!({"army": n, "general": general}),
        )?;
        if ok {
            state.done.insert(key, now);
            state.done.insert(format!("volled:{general}:{n}"), now);
        } else {
            // the cause is read from the refusal: this general is not asked for this army again
            // (the next eligible one of the list is), and the send no longer waits for a general
            state.done.insert(format!("volnot:{n}:{general}"), now);
            state.done.insert(format!("volgenfail:{n}"), now);
            state.skip(now, "volgen", n, 7 * DAY);
        }
        let skipped = if passed.is_empty() {
            String::new()
        } else {
            format!(" (passed over: {passed})")
        };
        let line = format!(
            "volunteers {id}: general {general} -> {n}: {ok} {why}{skipped}; why: {}",
            text(&form["why"])
        );
        super::plan_manage::note(state, "volunteers_force", line.clone());
        return Ok(Some(line));
    }
    // 3. the army group and its field marshal
    if let Some(group) = form_group(row) {
        let home: Vec<Value> = names
            .iter()
            .filter(|n| !sent_army(state, n))
            .filter_map(|n| row_of(n))
            .collect();
        let gkey = format!("volgroup:{id}");
        if !state.done.contains_key(&gkey)
            && home.len() == names.len()
            && !state.skipped(now, "volgroup", id)
        {
            let parents: Vec<&str> = home.iter().map(|a| text(&a["army_group"])).collect();
            if parents.iter().all(|p| *p == group) {
                state.done.insert(gkey.clone(), now);
            } else if !parents[0].is_empty() && parents.iter().all(|p| *p == parents[0]) {
                let from = parents[0].to_string();
                let (ok, why) = own_act(
                    state,
                    tools,
                    lease,
                    "hoi4_army_rename",
                    json!({"army": from, "name": group}),
                )?;
                if ok {
                    state.done.insert(gkey.clone(), now);
                } else {
                    state.skip(now, "volgroup", id, 7 * DAY);
                }
                return Ok(Some(format!(
                    "volunteers {id}: army group {from} named {group}: {ok} {why}"
                )));
            } else {
                let (ok, why) = own_act(
                    state,
                    tools,
                    lease,
                    "hoi4_army_group_create",
                    json!({"armies": names}),
                )?;
                if !ok {
                    state.skip(now, "volgroup", id, 7 * DAY);
                }
                return Ok(Some(format!(
                    "volunteers {id}: army group of {names:?}: {ok} {why}"
                )));
            }
        }
        let fkey = format!("volfm:{id}");
        if state.done.contains_key(&gkey)
            && !state.done.contains_key(&fkey)
            && !state.skipped(now, "volfm", id)
        {
            let spec = &form["group"];
            let prefer = strings(spec, "field_marshal");
            let have = list(&roster, "army_groups")
                .iter()
                .find(|g| text(&g["army_group"]) == group)
                .and_then(|g| g["field_marshal"].as_str().map(str::to_string));
            match have {
                Some(h) if prefer.is_empty() || prefer.contains(&h) => {
                    state.done.insert(fkey, now);
                }
                _ if prefer.is_empty() => {}
                _ => {
                    let Some((fm, passed)) = choose_leader(state, tools, &prefer, &group, now)
                    else {
                        state.skip(now, "volfm", id, 7 * DAY);
                        notes.push(format!(
                            "{id}: no field marshal of {prefer:?} is free for {group}"
                        ));
                        return Ok(None);
                    };
                    // one decision (plan_command, builder 274): a group someone already leads
                    // keeps him unless the plan's choice is better by the computed margin; never
                    // a promotion bought to replace a leader (pr6b 09.25/09.26: Leeb promoted
                    // and put over Rundstedt, who then led nothing)
                    if let Some(h) = have.as_deref() {
                        let read = tools.call("hoi4_commanders", &json!({})).ok();
                        let rows = read.as_ref().map_or(&[][..], |r| list(r, "commanders"));
                        let row = |n: &str| rows.iter().find(|c| text(&c["name"]) == n);
                        let promotes =
                            row(&fm).is_some_and(|c| !super::plan_formations::is_field_marshal(c));
                        let (replace, why) =
                            super::plan_command::keep_or_replace(row(h), row(&fm), promotes);
                        if !replace {
                            state.done.insert(fkey, now);
                            let line = format!(
                                "volunteers {id}: field marshal {h} kept on {group} ({why})"
                            );
                            super::plan_manage::note(state, "volunteers_force", line.clone());
                            return Ok(Some(line));
                        }
                    }
                    let pkey = format!("volprom:{fm}");
                    if spec["promote"].as_bool() == Some(true) && !state.done.contains_key(&pkey) {
                        let (ok, why) = state.act(
                            tools,
                            lease,
                            "hoi4_general_trait",
                            json!({"general": fm, "promote": true}),
                            "vol",
                        )?;
                        let code = super::plan_military::code(&why).to_string();
                        match super::plan_seams::promotion_answer(ok, &code) {
                            super::plan_seams::PromotionAnswer::Done => {
                                state.done.insert(pkey, now);
                            }
                            super::plan_seams::PromotionAnswer::WaitPower => {
                                let days = super::plan_military::cp_wait_days(&why);
                                state.skip(now, "volfm", id, days.max(1) * DAY);
                            }
                            // no route or a refusal: tried at most FM_TRIES times, then the group stands
                            // without a field marshal (its armies keep their generals): no repeated refusal
                            _ => {
                                if give_up(state, id, now) {
                                    notes.push(format!("{id}: {fm} could not be promoted ({why}): {group} stands without a field marshal"));
                                } else {
                                    state.skip(now, "volfm", id, 14 * DAY);
                                }
                            }
                        }
                        return Ok(Some(format!("volunteers {id}: promote {fm} to field marshal for {group}: {ok} {why}")));
                    }
                    let (ok, why) = own_act(
                        state,
                        tools,
                        lease,
                        "hoi4_army_commander",
                        json!({"army": group, "general": fm}),
                    )?;
                    if ok {
                        state.done.insert(fkey, now);
                    } else if !give_up(state, id, now) {
                        state.skip(now, "volfm", id, 7 * DAY);
                    }
                    let skipped = if passed.is_empty() {
                        String::new()
                    } else {
                        format!(" (passed over: {passed})")
                    };
                    let line = format!(
                        "volunteers {id}: field marshal {fm} -> {group}: {ok} {why}{skipped}"
                    );
                    super::plan_manage::note(state, "volunteers_force", line.clone());
                    return Ok(Some(line));
                }
            }
        }
    }
    // 4. send, once the war is on
    let open = row["when"].is_null()
        || super::judge(state, tools, &row["when"], now) == crate::plan_predicate::Truth::True;
    let unsent: Vec<String> = names
        .iter()
        .filter(|n| !sent_army(state, n))
        // a send stopped by a tool fault is not asked again
        .filter(|n| !state.done.contains_key(&format!("volfault:{id}:send:{n}")))
        .cloned()
        .collect();
    if open && !unsent.is_empty() && !state.skipped(now, "volunteers_try", id) {
        let world = countries(tools);
        let host_at_war = list(&world, "countries")
            .iter()
            .find(|c| text(&c["tag"]) == tag)
            .is_some_and(|c| c["at_war_with"].as_array().is_some_and(|w| !w.is_empty()));
        if host_at_war {
            state.done.entry(format!("volwar:{id}")).or_insert(now);
        } else if let Some(line) = war_over(state, tools, lease, id, tag, &world, &unsent, now)? {
            return Ok(Some(line));
        }
        if !host_at_war {
            state.skip(now, "volunteers_try", id, 7 * DAY);
            notes.push(if tag.is_empty() {
                format!("{id}: no side of the civil war to help yet: the host is at war with nobody (no volunteers can go)")
            } else {
                format!("{id}: {tag} is at war with nobody yet (no volunteers can go)")
            });
            return Ok(None);
        }
        for n in &unsent {
            // the general goes with his army: an army whose general is not settled waits (a week at most)
            // builder 285b: a led army, or one whose assignment failed once, goes now (send, then lead)
            let settled = state.done.contains_key(&format!("volgen:{n}"))
                || state.done.contains_key(&format!("volgenfail:{n}"))
                || row_of(n).is_some_and(|a| a["commander"].as_str().is_some())
                || strings(
                    &list(form, "armies")[names.iter().position(|x| x == n).unwrap_or(0)],
                    "general",
                )
                .is_empty()
                || done_at(state, &format!("volfirst:{id}")).is_some_and(|t| now >= t + 7 * DAY);
            if row_of(n).is_none() {
                continue;
            }
            if !settled {
                state.done.entry(format!("volfirst:{id}")).or_insert(now);
                continue;
            }
            let mut args = json!({"action": "send_volunteers", "army": n, "country": tag,
                "request_id": rid(&["vol-send", id, n, &now.to_string()]), "lease_token": lease});
            // builder 241: an air row that follows this land row (`after`) is asked for with the send: the
            // dialog's "Send Air Volunteers" box (the permission the wings' rebase needs; e234/AIR-STATE.md)
            // builder 271: an air ask that failed once is never asked again (`volairoff`): the land send goes plain
            if air_follows(plan, id)
                && !state.done.contains_key(&format!("volairasked:{id}"))
                && !state.done.contains_key(&format!("volairoff:{id}"))
            {
                args["air"] = json!(true);
            }
            let mut res = tools.call("hoi4_diplomacy_act", &args);
            // builder 271 (pr6a 16, pr6b 7 air sends refused, no legion sent): the air box is an addition to
            // the land send and never blocks it. A failed air send turns the ask off for this force (one
            // logged reason); when nothing was posted the plain send goes at once, else on the next try
            if args["air"] == json!(true) {
                let failed = match &res {
                    Ok(body) => strs(&body["receipt"]["detail"]["sent"]).is_empty(),
                    Err(_) => true,
                };
                if failed {
                    let why = match &res {
                        Ok(_) => "no division left with the air ask".to_string(),
                        Err(e) => format!("{} ({})", e.code, e.message),
                    };
                    state.done.insert(format!("volairoff:{id}"), now);
                    let line = format!(
                        "volunteers {id}: send_volunteers {n} with air volunteers failed, the land send goes without the air ask: {why}"
                    );
                    super::plan_manage::note(state, "volunteers_air_off", line.clone());
                    notes.push(line);
                    // posted or not known: the plain send waits for the step's own next try (a send the
                    // game took is read as sent then, never sent twice)
                    if matches!(&res, Err(e) if nothing_posted(e)) {
                        if let Some(o) = args.as_object_mut() {
                            o.remove("air");
                        }
                        args["request_id"] =
                            json!(rid(&["vol-send", id, n, "plain", &now.to_string()]));
                        res = tools.call("hoi4_diplomacy_act", &args);
                    }
                }
            }
            return Ok(Some(match res {
                Ok(body) => {
                    let gone = strs(&body["receipt"]["detail"]["sent"]);
                    if args["air"] == json!(true) && !gone.is_empty() {
                        // asked once: the permission stands for the war (REQUEST_AIR_VOLUNTEERS_SENT)
                        state.done.insert(format!("volairasked:{id}"), now);
                    }
                    for d in &gone {
                        state.done.insert(format!("volid:{id}:{d}"), now);
                    }
                    state
                        .manage
                        .volunteer_sent
                        .entry(id.to_string())
                        .or_default()
                        .extend(gone.iter().cloned());
                    state
                        .manage
                        .volunteer_side
                        .insert(id.to_string(), tag.to_string());
                    state.done.insert(format!("volsent:{id}:{n}"), now);
                    state.skip(now, SENT, id, FOREVER);
                    let line = format!("volunteers {id}: send_volunteers {n} -> {tag} ({} division(s) left: {gone:?})", gone.len());
                    super::plan_manage::note(state, "volunteers_force", line.clone());
                    line
                }
                Err(e) if tool_fault(e.code) => {
                    state.done.insert(format!("volfault:{id}:send:{n}"), now);
                    let line = format!(
                        "volunteers {id}: send_volunteers {n} STOPPED, tool fault {} ({}): the request is wrong, not the game; never retried",
                        e.code, e.message
                    );
                    super::plan_manage::note(state, "volunteers_fault", line.clone());
                    line
                }
                // builder 285b: the game refuses a further legion while another of the force is
                // abroad: the cap is used (the war's own check); this legion can no longer go and
                // goes back into its home army at once
                Err(e)
                    if e.code == "refused_by_game" && names.iter().any(|m| sent_army(state, m)) =>
                {
                    state.done.insert(format!("volfault:{id}:send:{n}"), now);
                    let (ok, why) = dissolve(state, tools, lease, n, now)?;
                    let line = format!(
                        "volunteers {id}: {n} cannot be sent ({}: the cap is used by the force abroad); dissolved into its home army: {ok} {why}",
                        e.code
                    );
                    super::plan_manage::note(state, "volunteers_force", line.clone());
                    line
                }
                Err(e) => {
                    state.skip(now, "volunteers_try", id, retry_after(e.code));
                    format!(
                        "volunteers {id}: send_volunteers {n} -> {tag}: {} ({})",
                        e.code, e.message
                    )
                }
            }));
        }
    }
    // 5. fight abroad: the force is one more army of ours at war, in its host's war, driven by the
    // war step itself (plan_run.rs war_abroad): a front facing the state it attacks, the offensive,
    // the planning wait, the execute, rests at low organisation or supply, the pocket fall-back, the
    // stall answers and the encirclement search, exactly as for our own armies (builder 241; pr193a:
    // the one front of the old step was "executed" six times by a card the bar never showed)
    let arrived: Vec<String> = names
        .iter()
        .filter(|n| {
            done_at(state, &format!("volsent:{id}:{n}")).is_some_and(|t| now >= t + ARRIVAL)
        })
        .cloned()
        .collect();
    if arrived.is_empty() {
        return Ok(None);
    }
    let rows: Vec<Value> = arrived.iter().filter_map(|n| row_of(n)).collect();
    if rows.is_empty() {
        if !state.skipped(now, "volfront", id) {
            state.skip(now, "volfront", id, 7 * DAY);
            notes.push(format!(
                "{id}: {arrived:?} not readable abroad ({} division id(s) registered): no order can be given",
                abroad.len()
            ));
        }
        return Ok(None);
    }
    let world = countries(tools);
    let enemies = enemies_of(tag, &world);
    if enemies.is_empty() {
        if let Some(line) = war_over(state, tools, lease, id, tag, &world, &[], now)? {
            return Ok(Some(line));
        }
    }
    if let Some(line) = regroup_abroad(state, tools, row, id, &rows, &roster, lease, now)? {
        return Ok(Some(line));
    }
    if enemies.is_empty() {
        notes.push(format!(
            "{id}: {tag} is at war with nobody: nothing to fight"
        ));
        return Ok(None);
    }
    if let Some(out) = group_war(
        state, tools, plan, row, id, tag, &enemies, &rows, &roster, lease, now,
    )? {
        return Ok(out.map(|line| {
            let line = format!("volunteers {id} in {tag}'s war: {line}");
            super::plan_manage::note(state, "volunteers_war", line.clone());
            line
        }));
    }
    let force = super::Abroad {
        host: tag.to_string(),
        enemies,
        armies: rows.iter().map(|a| text(&a["army"]).to_string()).collect(),
        rules: row["war"].clone(),
    };
    let out = super::war_abroad(state, tools, plan, lease, now, &force)?;
    Ok(out.map(|line| {
        let line = format!("volunteers {id} in {tag}'s war: {line}");
        super::plan_manage::note(state, "volunteers_war", line.clone());
        line
    }))
}

/// Days a force's battle plan plans before it executes when no planning read reaches the floor.
const GROUP_PLAN_DAYS: GameHour = 5 * DAY;
/// The planning bonus (0..1, the armies' `planning.mean`) at which the group's plan executes.
const GROUP_PLAN_READY: f64 = 0.25;

/// seat 299 (live1206, 1936.10): a force of two or more armies standing in its army group fights
/// as ONE battle plan under its field marshal, the way a player sends a volunteer corps: one
/// group front along the host's whole side of the border against the host's enemies (`against`
/// + `host`: one plan root per border section, the group's divisions shared over them by the
/// game), the offensive onto the row's `war.objective` states when it names any (else the front
/// alone, executed, attacks where it is favourable), the planning wait, the execute; at rest
/// under the force's own limits (`abroad_plan`: our war's, over `war.abroad`, over the row's own
/// `war`) judged on this pass's hoi4_supply read, and back in when fresh. It never moves an army
/// by itself: no move mode, no step into a state. None when the force is not one group (its
/// armies then fight one by one in the war step, `war_abroad`); Some(None) when the group waits.
#[allow(clippy::too_many_arguments)]
fn group_war(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    row: &Value,
    id: &str,
    tag: &str,
    enemies: &[String],
    rows: &[Value],
    roster: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<Option<String>>> {
    let Some(group) = form_group(row) else {
        return Ok(None);
    };
    if rows.len() < 2 || !rows.iter().all(|a| text(&a["army_group"]) == group) {
        return Ok(None);
    }
    let Some(grow) = list(roster, "army_groups")
        .iter()
        .find(|g| text(&g["army_group"]) == group)
        .cloned()
    else {
        return Ok(None);
    };
    if state.skipped(now, "volgroupwar", id) {
        return Ok(Some(None));
    }
    let force = super::Abroad {
        host: tag.to_string(),
        enemies: enemies.to_vec(),
        armies: rows.iter().map(|a| text(&a["army"]).to_string()).collect(),
        rules: row["war"].clone(),
    };
    let side = super::abroad_plan(plan, &force);
    let limits = super::plan_war::Limits::of(&side);
    // this pass's read: the limits are judged on it and the hold line names it with its date
    let read = tools.call("hoi4_supply", &json!({})).ok();
    let fighting = super::plan_war::fighting_organisation(read.as_ref());
    let fill = super::plan_war::army_fill(read.as_ref());
    let mut condition: std::collections::HashMap<String, (f64, f64)> = Default::default();
    for a in read.as_ref().map(|r| list(r, "armies")).unwrap_or_default() {
        let name = text(&a["army"]).to_string();
        if !force.armies.contains(&name) {
            continue;
        }
        let org = match fighting.get(&name) {
            Some(o) => *o,
            None => match a["organisation_mean"].as_f64() {
                Some(o) => o,
                None => continue,
            },
        };
        let supply = a["supply_percent_mean"].as_f64().unwrap_or(100.0);
        condition.insert(name, (org, supply));
    }
    super::plan_war::observe(state, &condition);
    let rest_key = format!("volgrest:{id}");
    let resting = state.done.contains_key(&rest_key);
    let ready = |state: &State, name: &str| -> bool {
        let Some(&(org, supply)) = condition.get(name) else {
            // no read for this army: the limits cannot hold it
            return true;
        };
        let under = limits.underfilled(fill.get(name).copied());
        if resting {
            limits.fresh(state, name, org) && limits.supplied(supply) && !under
        } else {
            !(limits.tired(state, name, org) || limits.starving(supply) || under)
        }
    };
    let fit: Vec<String> = rows
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .filter(|n| ready(&*state, n.as_str()))
        .collect();
    let read_line = || -> String {
        let mut parts: Vec<String> = rows
            .iter()
            .map(|a| {
                let n = text(&a["army"]);
                match condition.get(n) {
                    Some((o, s)) => {
                        let f = fill
                            .get(n)
                            .map(|f| format!(", equipment fill {:.0}%", f * 100.0))
                            .unwrap_or_default();
                        format!("{n} organisation {o:.0}, supply {s:.0}%{f}")
                    }
                    None => format!("{n} not in the supply read"),
                }
            })
            .collect();
        parts.push(format!("read {}", super::hour_ymd(now)));
        parts.join("; ")
    };
    let has_front = !list(&grow, "plan").is_empty()
        || rows
            .iter()
            .all(|a| a["battle_plan_orders"].as_u64().unwrap_or(0) > 0);
    let executing = rows.iter().any(|a| a["plan_executing"] == json!(true));
    let front_key = format!("volgfront:{id}");
    // 1. the group's front: lines are drawn whatever the limits read (drawing is no attack)
    if !has_front {
        state.done.remove(&format!("volgoff:{id}"));
        let Some(click) = rows.iter().find_map(|a| a["main_state"].as_i64()) else {
            state.skip(now, "volgroupwar", id, DAY);
            return Ok(Some(None));
        };
        let (ok, why) = own_act(
            state,
            tools,
            lease,
            "hoi4_army_front",
            json!({"army": group, "state_id": click, "against": enemies, "host": tag}),
        )?;
        if ok {
            state.done.insert(front_key, now);
        }
        state.skip(now, "volgroupwar", id, if ok { DAY } else { 2 * DAY });
        return Ok(Some(Some(format!(
            "front of {group} (field marshal {}) along {tag}'s border against {enemies:?}: {ok} {why}",
            grow["field_marshal"].as_str().unwrap_or("none")
        ))));
    }
    // 2. its offensive onto the row's objective, once per front
    let objective: Vec<i64> = list(&row["war"], "objective")
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    let off_key = format!("volgoff:{id}");
    if !objective.is_empty() && !executing && !state.done.contains_key(&off_key) {
        let mut args = if objective.len() >= 2 {
            json!({"army": group, "state_id": objective[0],
                "states": objective.iter().take(12).collect::<Vec<_>>()})
        } else {
            json!({"army": group, "state_id": objective[0]})
        };
        if objective.len() == 1 {
            super::abroad_args(tools, tag, enemies, "hoi4_army_offensive", &mut args);
        }
        let (ok, why) = own_act(state, tools, lease, "hoi4_army_offensive", args)?;
        // drawn or not, once: a front without its offensive still executes
        state.done.insert(off_key, now);
        state.skip(now, "volgroupwar", id, DAY);
        return Ok(Some(Some(format!(
            "offensive of {group} onto {objective:?}: {ok} {why}"
        ))));
    }
    // 3. worn while executing: the whole group rests (one order), its lines stay
    if fit.is_empty() {
        let line = format!("{group} gets no attack order: {}", read_line());
        super::plan_manage::note(state, &format!("hold:{group}"), line.clone());
        if executing {
            let (ok, why) = own_act(
                state,
                tools,
                lease,
                "hoi4_army_plan",
                json!({"army": group, "execute": false}),
            )?;
            if ok {
                state.done.insert(rest_key, now);
            }
            state.skip(now, "volgroupwar", id, DAY);
            return Ok(Some(Some(format!("rest {group}: {ok} {why} ({})", read_line()))));
        }
        state.skip(now, "volgroupwar", id, DAY);
        return Ok(Some(None));
    }
    super::plan_manage::note(
        state,
        &format!("hold:{group}"),
        format!("{group} holds nothing: {}", read_line()),
    );
    if executing {
        return Ok(Some(None));
    }
    // 4. the planning wait, then the execute (the whole group, one order)
    let drawn = state.done.get(&front_key).copied().unwrap_or(now);
    let planned = rows
        .iter()
        .filter_map(|a| a["planning"]["mean"].as_f64())
        .fold(0.0_f64, f64::max);
    if planned < GROUP_PLAN_READY && now - drawn < GROUP_PLAN_DAYS {
        state.skip(now, "volgroupwar", id, DAY);
        return Ok(Some(None));
    }
    let (ok, why) = own_act(
        state,
        tools,
        lease,
        "hoi4_army_plan",
        json!({"army": group, "execute": true}),
    )?;
    if ok {
        state.done.remove(&rest_key);
    }
    state.skip(now, "volgroupwar", id, DAY);
    Ok(Some(Some(format!(
        "execute {group}'s battle plan ({} of {} armies fit): {ok} {why} ({})",
        fit.len(),
        rows.len(),
        read_line()
    ))))
}

/// builder 285 (pr7b): the host's war ended (the game brought Legion Condor home 1938.12.20-1939.01.03)
/// while Legion Condor II was never sent; it then stood idle at home with no order for the rest
/// of the leg. A force whose host was seen at war (`volwar`, or an army already sent) and is now at
/// war with nobody is done: nothing more is sent, no recall is asked of a war that is over, and
/// the armies merge back into the armies they were raised from (the recall's release path).
#[allow(clippy::too_many_arguments)]
fn war_over(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    id: &str,
    tag: &str,
    world: &Value,
    unsent: &[String],
    now: GameHour,
) -> Result<Option<String>> {
    // a failed read of the countries is no peace: only a read that lists countries decides
    if list(world, "countries").is_empty() {
        return Ok(None);
    }
    let seen = state.done.contains_key(&format!("volwar:{id}"))
        || state
            .done
            .keys()
            .any(|k| k.starts_with(&format!("volsent:{id}:")));
    if !seen || state.done.contains_key(&format!("volrecalled:{id}")) {
        return Ok(None);
    }
    state.done.insert(format!("volrecalled:{id}"), now);
    state.skip(now, DONE, id, FOREVER);
    // builder 285b (pr9b: Legion Condor II never sent, 'not merged back in 90 days', idle in 67 to
    // the end): a legion that never left is home already and goes back into its army at once
    let mut never = String::new();
    for n in unsent {
        let (ok, why) = dissolve(state, tools, lease, n, now)?;
        never.push_str(&format!(
            "; {n} never sent, dissolved into its home army: {ok} {why}"
        ));
    }
    let line = format!(
        "volunteers {id}: {tag}'s war is over (at war with nobody): the force is done and merges back into the armies it came from{never}"
    );
    super::plan_manage::note(state, "volunteers_force", line.clone());
    Ok(Some(line))
}

/// builder 285b: a legion of the force that will not be sent (its war ended, or the cap is used
/// by the force abroad) merges into the army it was raised from (`voldonor`), at once; an army
/// with no recorded donor stays as it is (the plan's own steps own it).
fn dissolve(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    n: &str,
    now: GameHour,
) -> Result<(bool, String)> {
    let prefix = format!("voldonor:{n}:");
    let Some(donor) = state
        .done
        .keys()
        .find_map(|k| k.strip_prefix(&prefix).map(str::to_string))
    else {
        return Ok((false, "no army it was raised from is recorded".into()));
    };
    let (ok, why) = own_act(
        state,
        tools,
        lease,
        "hoi4_army_merge",
        json!({"source": n, "target": donor}),
    )?;
    if ok {
        state.done.insert(format!("voldissolved:{n}"), now);
    }
    Ok((ok, format!("-> {donor} {why}")))
}

/// builder 241: the game takes an arriving force out of our army group (pr193a: Condor read no army
/// group from 1936.08.05, the day the legions stood in Galicia, and Leeb led nothing): the group is
/// formed again abroad, named, and its field marshal (the one chosen at home) leads it again. Each
/// of the two (the group, the field marshal) is tried at most FM_TRIES times, then the armies fight
/// on without it: no repeated refusal.
#[allow(clippy::too_many_arguments)]
fn regroup_abroad(
    state: &mut State,
    tools: &dyn Tools,
    row: &Value,
    id: &str,
    rows: &[Value],
    roster: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let Some(group) = form_group(row) else {
        return Ok(None);
    };
    if rows.len() < 2 || state.skipped(now, "volregroup", id) {
        return Ok(None);
    }
    let tries = |state: &State, kind: &str| -> usize {
        (1..=FM_TRIES)
            .filter(|k| state.done.contains_key(&format!("{kind}:{id}:{k}")))
            .count()
    };
    let spend = |state: &mut State, kind: &str| {
        let k = tries(state, kind) + 1;
        state.done.insert(format!("{kind}:{id}:{k}"), now);
    };
    let parents: Vec<&str> = rows.iter().map(|a| text(&a["army_group"])).collect();
    let armies: Vec<String> = rows.iter().map(|a| text(&a["army"]).to_string()).collect();
    if parents.iter().all(|p| *p == group) {
        // the group stands: its field marshal
        let led = list(roster, "army_groups")
            .iter()
            .find(|g| text(&g["army_group"]) == group)
            .is_some_and(|g| g["field_marshal"].as_str().is_some_and(|f| !f.is_empty()));
        if led || tries(state, "volfmabroad") >= FM_TRIES {
            return Ok(None);
        }
        let prefer = strings(&row["form"]["group"], "field_marshal");
        let Some((fm, _)) = choose_leader(state, tools, &prefer, &group, now) else {
            return Ok(None);
        };
        spend(state, "volfmabroad");
        let (ok, why) = own_act(
            state,
            tools,
            lease,
            "hoi4_army_commander",
            json!({"army": group, "general": fm}),
        )?;
        if !ok {
            state.skip(now, "volregroup", id, 7 * DAY);
        }
        return Ok(Some(format!(
            "volunteers {id}: field marshal {fm} -> {group} again, abroad: {ok} {why}"
        )));
    }
    if tries(state, "volregroup") >= FM_TRIES {
        return Ok(None);
    }
    spend(state, "volregroup");
    let (line, (ok, why)) = if !parents[0].is_empty() && parents.iter().all(|p| *p == parents[0]) {
        let from = parents[0].to_string();
        (
            format!("army group {from} named {group}"),
            own_act(
                state,
                tools,
                lease,
                "hoi4_army_rename",
                json!({"army": from, "name": group}),
            )?,
        )
    } else {
        (
            format!("army group of {armies:?} formed again abroad"),
            own_act(
                state,
                tools,
                lease,
                "hoi4_army_group_create",
                json!({"armies": armies}),
            )?,
        )
    };
    if !ok {
        state.skip(now, "volregroup", id, 7 * DAY);
    }
    Ok(Some(format!("volunteers {id}: {line}: {ok} {why}")))
}

/// Days after the recall before the force is looked for at home: VOLUNTEERS_RECALL_DAYS_PER_UNIT 2 a division (at most
/// 4 here) plus the transfer (VOLUNTEERS_TRANSFER_SPEED 14) and margin.
const HOME_AFTER: GameHour = 24 * DAY;
/// How long a release may keep trying before the force is left to the plan's ordinary steps as it stands.
const RELEASE_GIVE_UP: GameHour = 90 * DAY;

/// engineer 231: the recalled force goes back to the plan: each army home merges into the army it was raised from
/// (the done-memory `voldonor:<army>:<donor>`), so the empty army and its group disappear and the general and field
/// marshal are free for the formations the plan gives them later (Kleist's Panzergruppe Süd, Manstein's army after
/// Poland): the plan's own steps assign them without reassigning anyone.
#[allow(clippy::too_many_arguments)]
fn release(
    state: &mut State,
    tools: &dyn Tools,
    row: &Value,
    id: &str,
    lease: &str,
    now: GameHour,
    notes: &mut Vec<String>,
) -> Result<Option<String>> {
    let since = done_at(state, &format!("volrecalled:{id}")).unwrap_or(now);
    if now < since + HOME_AFTER || state.skipped(now, "volrelease", id) {
        return Ok(None);
    }
    let names = form_armies(row);
    let roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
    let present = |n: &str| {
        list(&roster, "armies")
            .iter()
            .any(|a| text(&a["army"]) == n)
    };
    let left: Vec<String> = names.iter().filter(|n| present(n)).cloned().collect();
    // builder 285b: the give-up counts a merge the game refused, not days the lane had no turn
    // (pr9b: the first release turn after 90 starved days gave up without one merge asked)
    let failed = state.done.contains_key(&format!("volrelfail:{id}"));
    if left.is_empty() || (failed && now >= since + RELEASE_GIVE_UP) {
        state.done.insert(format!("volreleased:{id}"), now);
        let line = if left.is_empty() {
            format!("volunteers {id}: the force is home and merged back; its armies are the plan's again")
        } else {
            format!(
                "volunteers {id}: {left:?} not merged back in {} days: left to the plan's steps as they stand",
                RELEASE_GIVE_UP / DAY
            )
        };
        super::plan_manage::note(state, "volunteers_force", line.clone());
        return Ok(Some(line));
    }
    let n = &left[0];
    let prefix = format!("voldonor:{n}:");
    let donor = state
        .done
        .keys()
        .find_map(|k| k.strip_prefix(&prefix).map(str::to_string));
    let Some(donor) = donor.filter(|d| present(d)) else {
        // the army it came from is gone: the next force army takes it, else it stays an army of the plan's own
        if let Some(other) = left.get(1).cloned() {
            let (ok, why) = own_act(
                state,
                tools,
                lease,
                "hoi4_army_merge",
                json!({"source": n, "target": other}),
            )?;
            if !ok {
                state.done.insert(format!("volrelfail:{id}"), now);
                state.skip(now, "volrelease", id, 7 * DAY);
            }
            return Ok(Some(format!(
                "volunteers {id}: {n} merges into {other} (the army it was raised from is gone): {ok} {why}"
            )));
        }
        state.done.insert(format!("volreleased:{id}"), now);
        notes.push(format!(
            "{id}: {n} stays an army of its own (the army it was raised from is gone)"
        ));
        return Ok(None);
    };
    let (ok, why) = own_act(
        state,
        tools,
        lease,
        "hoi4_army_merge",
        json!({"source": n, "target": donor}),
    )?;
    if !ok {
        state.done.insert(format!("volrelfail:{id}"), now);
        state.skip(now, "volrelease", id, 7 * DAY);
    }
    let line = format!("volunteers {id}: home: {n} merges back into {donor}: {ok} {why}");
    super::plan_manage::note(state, "volunteers_force", line.clone());
    Ok(Some(line))
}

/// Refused field-marshal steps (promotion or assignment) a force tries before it goes on without one.
const FM_TRIES: usize = 3;

/// Count one refused field-marshal step; at FM_TRIES the step is closed (`volfm:<id>` done) and true is returned.
fn give_up(state: &mut State, id: &str, now: GameHour) -> bool {
    let prefix = format!("volfmtry:{id}:");
    let n = state.done.keys().filter(|k| k.starts_with(&prefix)).count() + 1;
    state.done.insert(format!("{prefix}{n}"), now);
    if n >= FM_TRIES {
        state.done.insert(format!("volfm:{id}"), now);
        return true;
    }
    false
}

/// Transfer days (VOLUNTEERS_TRANSFER_SPEED 14 in 1.20.1) and two days' margin before the force is looked for abroad.
const ARRIVAL: GameHour = 16 * DAY;

/// builder 241: every country at war with the host, the one holding most states first (the war step
/// fights all of them; a civil war has one).
pub(super) fn enemies_of(host: &str, world: &Value) -> Vec<String> {
    let mut at: Vec<(i64, String)> = list(world, "countries")
        .iter()
        .filter(|c| {
            c["at_war_with"]
                .as_array()
                .is_some_and(|w| w.iter().any(|t| t.as_str() == Some(host)))
        })
        .map(|c| {
            (
                c["states"].as_i64().unwrap_or(0),
                text(&c["tag"]).to_string(),
            )
        })
        .filter(|(_, t)| !t.is_empty())
        .collect();
    at.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    at.into_iter().map(|(_, t)| t).collect()
}

/// The host's enemy: the country at war with it that holds the most states (a civil war's other side).
#[cfg(test)]
pub(super) fn enemy_of(host: &str, world: &Value) -> Option<String> {
    enemies_of(host, world).into_iter().next()
}

/// Raise one army of the force: `form.divisions` divisions of `form.templates` (first template first) from the home
/// armies no operation or other force owns (the one holding most of them first), detached as one new army and given
/// the plan's name in the same step (a nameless army would be raised again).
#[allow(clippy::too_many_arguments)]
fn raise(
    state: &mut State,
    tools: &dyn Tools,
    row: &Value,
    name: &str,
    k: usize,
    roster: &Value,
    lease: &str,
    now: GameHour,
) -> Result<String> {
    let form = &row["form"];
    let id = text(&row["id"]);
    let templates = strings(form, "templates");
    let per = form["divisions"].as_u64().unwrap_or(1).clamp(1, 18) as usize;
    let present: Vec<String> = list(roster, "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .collect();
    let supply = tools.call("hoi4_supply", &json!({}))?;
    let divs = list(&supply, "divisions");
    // per donor army: its divisions of the templates, the plan's template order first
    let mut best: Option<(String, Vec<String>)> = None;
    for donor in &present {
        if state.op_owned.contains_key(donor) || donor == name {
            continue;
        }
        let mut pick: Vec<(usize, String)> = divs
            .iter()
            .filter(|d| text(&d["army"]) == donor.as_str())
            .filter_map(|d| {
                let t = text(&d["template"]);
                templates
                    .iter()
                    .position(|x| x == t)
                    .map(|p| (p, text(&d["id"]).to_string()))
            })
            .filter(|(_, i)| !i.is_empty())
            .collect();
        pick.sort();
        let size = list(roster, "armies")
            .iter()
            .find(|a| text(&a["army"]) == donor.as_str())
            .and_then(|a| a["division_count"].as_u64())
            .unwrap_or(0) as usize;
        let ids: Vec<String> = pick.into_iter().map(|(_, i)| i).take(per).collect();
        // the donor keeps a division (the game keeps a lone division in its army)
        if ids.is_empty() || ids.len() >= size {
            continue;
        }
        if best.as_ref().is_none_or(|(_, b)| ids.len() > b.len()) {
            best = Some((donor.clone(), ids));
        }
    }
    let Some((donor, pick)) = best else {
        state.skip(now, "volraise", name, 7 * DAY);
        return Ok(format!(
            "volunteers {id}: no home army holds divisions of {templates:?} for {name} (asked again in a week)"
        ));
    };
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_army_detach",
        json!({"army": donor, "divisions": pick}),
        "vol",
    )?;
    if !ok {
        state.skip(now, "volraise", name, 3 * DAY);
        return Ok(format!(
            "volunteers {id}: raise {name} (army {}) from {donor}: {ok} {why}",
            k + 1
        ));
    }
    let after = tools.call("hoi4_armies", &json!({"threat": false}))?;
    let Some(new) = list(&after, "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .find(|n| !present.contains(n))
    else {
        state.skip(now, "volraise", name, DAY);
        return Ok(format!(
            "volunteers {id}: raise {name}: detached from {donor}, no new army seen"
        ));
    };
    // the army it goes back to after the recall (release)
    state.done.insert(format!("voldonor:{name}:{donor}"), now);
    let (ok2, why2) = own_act(
        state,
        tools,
        lease,
        "hoi4_army_rename",
        json!({"army": new, "name": name}),
    )?;
    if !ok2 {
        state.skip(now, "volraise", name, 3 * DAY);
    }
    let line = format!(
        "volunteers {id}: raised {name} from {donor}: {} division(s) {pick:?} ({ok} {why}); named {name}: {ok2} {why2}",
        pick.len()
    );
    super::plan_manage::note(state, "volunteers_force", line.clone());
    Ok(line)
}

/// The strings of a JSON array (missing or not an array: none).
fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// The `opinion_gate ...` sentence of an attaché refusal (the threshold from the game's defines), for the note.
fn gate_text(message: &str) -> &str {
    message
        .find("opinion_gate")
        .map_or("", |i| &message[i..])
        .split(';')
        .next()
        .unwrap_or("")
}

/// The countries the player's diplomacy shows, with ideology and wars (hoi4_diplomacy_countries, every page).
fn countries(tools: &dyn Tools) -> Value {
    let mut all = Vec::new();
    for page in 0..5 {
        let Ok(r) = tools.call(
            "hoi4_diplomacy_countries",
            &json!({"limit": 200, "offset": page * 200}),
        ) else {
            break;
        };
        let rows = list(&r, "countries");
        let n = rows.len();
        all.extend(rows.iter().cloned());
        if n < 200 || all.len() as u64 >= r["total_matching"].as_u64().unwrap_or(0) {
            break;
        }
    }
    json!({ "countries": all })
}

/// The ideologies a row's `side` prefers, in order ("ours" stays a word: [`pick_side`] reads the player's).
fn side_prefs(side: &Value) -> Vec<String> {
    match side {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// The side of `base`'s civil war a row helps: `base` itself or a country created in the game (`?<index>`) at war
/// with it, whose ruling ideology comes first in `prefs` ("ours" = the player's ruling ideology); a tie goes to the
/// one with more states. None while no side rules by any of them (the war not begun, or ideologies unread).
pub(super) fn pick_side(base: &str, prefs: &[String], world: &Value) -> Option<String> {
    let rows = list(world, "countries");
    let ours = rows
        .iter()
        .find(|c| c["is_player"].as_bool() == Some(true))
        .and_then(|c| c["ideology"].as_str())
        .map(str::to_string);
    let at_war_with_base = |c: &Value| {
        c["at_war_with"]
            .as_array()
            .is_some_and(|w| w.iter().any(|t| t.as_str() == Some(base)))
    };
    let sides: Vec<&Value> = rows
        .iter()
        .filter(|c| {
            let tag = text(&c["tag"]);
            tag == base || (tag.starts_with('?') && at_war_with_base(c))
        })
        .collect();
    for pref in prefs {
        let want = if pref == "ours" {
            match &ours {
                Some(o) => o.as_str(),
                None => continue,
            }
        } else {
            pref.as_str()
        };
        if let Some(best) = sides
            .iter()
            .filter(|c| c["ideology"].as_str() == Some(want))
            .max_by_key(|c| c["states"].as_i64().unwrap_or(0))
        {
            return Some(text(&best["tag"]).to_string());
        }
    }
    None
}

/// Improve relations with a country through the diplomacy tool (the player's own action; it costs the game's
/// political power, BASE_IMPROVE_RELATION_COST, and its upkeep).
fn improve_relations(tools: &dyn Tools, tag: &str, lease: &str, now: GameHour) -> Result<()> {
    tools
        .call(
            "hoi4_diplomacy_act",
            &json!({"action": "improve_relations", "country": tag,
                "request_id": rid(&["vol-improve", tag, &now.to_string()]), "lease_token": lease}),
        )
        .map(|_| ())
}

/// Stop the relations improvement the attaché rule started (its upkeep is political power each day).
fn stop_improving(tools: &dyn Tools, tag: &str, lease: &str, now: GameHour) {
    let _ = tools.call(
        "hoi4_diplomacy_act",
        &json!({"action": "stop_improving_relations", "country": tag,
            "request_id": rid(&["vol-stopimprove", tag, &now.to_string()]), "lease_token": lease}),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(std::cell::RefCell<Vec<Value>>);
    impl Tools for Fake {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if name == "hoi4_diplomacy_act" {
                self.0.borrow_mut().push(args.clone());
                return Ok(json!({"receipt": {"status": "Unobservable"}}));
            }
            Ok(json!({}))
        }
    }

    #[test]
    fn plan_rows_send_then_recall_through_the_diplomacy_tool() {
        let plan = json!({"volunteers": [
            {"id": "vol_spain", "target": "SPD", "kind": "land", "army": "Legion Condor",
                "until": "date >= 1939.4.1", "why": "x"},
            {"id": "att_spain", "target": "SPD", "kind": "attache", "why": "x"},
            {"id": "vol_air", "target": "SPD", "kind": "air", "why": "x"}]});
        let tools = Fake(std::cell::RefCell::new(Vec::new()));
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.9.1").unwrap();
        let out = volunteers_step(&mut state, &tools, &plan, "l", t0).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: send_volunteers vol_spain to SPD")
        );
        let out = volunteers_step(&mut state, &tools, &plan, "l", t0 + DAY + 1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: send_attache att_spain to SPD")
        );
        assert_eq!(
            volunteers_step(&mut state, &tools, &plan, "l", t0 + 2 * DAY + 2).unwrap(),
            None
        );
        let t1 = crate::plan_predicate::date_hour("1939.4.2").unwrap();
        let out = volunteers_step(&mut state, &tools, &plan, "l", t1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: recall_volunteers vol_spain to SPD")
        );
        let sent = tools.0.borrow();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0]["action"], "send_volunteers");
        assert_eq!(sent[0]["army"], "Legion Condor");
        assert_eq!(sent[0]["country"], "SPD");
        assert_eq!(sent[1]["action"], "send_attache");
        assert_eq!(sent[2]["action"], "recall_volunteers");
        drop(sent);
        assert_eq!(
            volunteers_step(&mut state, &tools, &plan, "l", t1 + 2 * DAY + 2).unwrap(),
            None
        );
        assert!(super::super::plan_manage::note_of(&state, "volunteers")
            .is_some_and(|n| n.contains("hoi4_air_rebase")));
    }

    /// How the fake answers one diplomacy call.
    type Answer = Box<dyn Fn(&Value) -> Result<Value>>;

    /// engineer 145: a scripted fake: diplomacy calls are recorded and answered by `answer`; countries by `world`.
    struct Script {
        calls: std::cell::RefCell<Vec<Value>>,
        world: Value,
        answer: Answer,
    }
    impl Tools for Script {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            match name {
                "hoi4_diplomacy_countries" => Ok(self.world.clone()),
                "hoi4_diplomacy_act" => {
                    self.calls.borrow_mut().push(args.clone());
                    (self.answer)(args)
                }
                _ => Ok(json!({})),
            }
        }
    }

    fn spain_at_war() -> Value {
        json!({"total_matching": 4, "countries": [
            {"tag": "GER", "is_player": true, "ideology": "fascism", "states": 30, "at_war_with": []},
            {"tag": "SPR", "ideology": "neutrality", "states": 16, "at_war_with": ["?440"]},
            {"tag": "?440", "ideology": "democratic", "states": 10, "at_war_with": ["SPR"]},
            {"tag": "SOV", "ideology": "communism", "states": 80, "at_war_with": []}]})
    }

    #[test]
    fn the_side_of_a_civil_war_is_resolved_from_the_rulers_ideology() {
        let w = spain_at_war();
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // 1.20.1 with La Resistance: the original SPR is the Nationalists (neutrality), the Republic a created country
        assert_eq!(
            pick_side("SPR", &p(&["fascism", "neutrality"]), &w).as_deref(),
            Some("SPR")
        );
        assert_eq!(
            pick_side("SPR", &p(&["communism", "democratic"]), &w).as_deref(),
            Some("?440")
        );
        // no side rules by our own ideology (fascism): none
        assert_eq!(pick_side("SPR", &p(&["ours"]), &w), None);
        // before the war only the original country stands: its ruler decides
        let before = json!({"countries": [{"tag": "GER", "is_player": true, "ideology": "fascism"},
            {"tag": "SPR", "ideology": "democratic", "states": 26, "at_war_with": []}]});
        assert_eq!(
            pick_side("SPR", &p(&["democratic"]), &before).as_deref(),
            Some("SPR")
        );
        assert_eq!(pick_side("SPR", &p(&["neutrality"]), &before), None);
        // a created country at war with someone else is no side of this war
        let other = json!({"countries": [{"tag": "?441", "ideology": "fascism", "states": 3, "at_war_with": ["CHI"]},
            {"tag": "SPR", "ideology": "democratic", "states": 26, "at_war_with": []}]});
        assert_eq!(pick_side("SPR", &p(&["fascism"]), &other), None);
    }

    #[test]
    fn a_republican_volunteer_row_goes_to_the_created_country_in_groups_and_recalls_by_id() {
        let tools = Script {
            calls: Default::default(),
            world: spain_at_war(),
            answer: Box::new(
                |a: &Value| match (text(&a["action"]), a.get("division_ids")) {
                    ("send_volunteers", None) => Ok(json!({"receipt": {"status": "Diverged",
                    "detail": {"sent": ["33:e", "33:f"], "not_sent": ["33:10"]}}})),
                    ("send_volunteers", Some(_)) => {
                        Err(crate::error::Error::new("refused_by_game", "cap"))
                    }
                    ("recall_volunteers", _) => Err(crate::error::Error::new(
                        "action_unconfirmed",
                        "no read-back",
                    )),
                    _ => Ok(json!({"receipt": {"status": "Verified"}})),
                },
            ),
        };
        let plan = json!({"volunteers": [{"id": "rep", "target": "SPR", "side": ["communism", "democratic"],
            "kind": "land", "army": "Volunteers", "until": "date >= 1938.1.1", "why": "x"}]});
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.9.1").unwrap();
        let out = volunteers_step(&mut state, &tools, &plan, "l", t0).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: send_volunteers rep to ?440")
        );
        // the rest the receipt named goes next, by id; the cap refuses it and the send is over
        assert_eq!(
            volunteers_step(&mut state, &tools, &plan, "l", t0 + DAY + 1).unwrap(),
            None
        );
        assert_eq!(
            volunteers_step(&mut state, &tools, &plan, "l", t0 + 2 * DAY + 2).unwrap(),
            None
        );
        let t1 = crate::plan_predicate::date_hour("1938.1.2").unwrap();
        let out = volunteers_step(&mut state, &tools, &plan, "l", t1).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: recall_volunteers rep to ?440")
        );
        let calls = tools.calls.borrow();
        assert_eq!(calls.len(), 3, "{calls:?}");
        assert_eq!(calls[1]["division_ids"], json!(["33:10"]));
        assert_eq!(calls[1]["army"], "Volunteers");
        assert_eq!(calls[2]["action"], "recall_volunteers");
        assert_eq!(calls[2]["country"], "?440");
        assert_eq!(calls[2]["division_ids"], json!(["33:e", "33:f"]));
        assert!(calls[2].get("army").is_none());
    }

    #[test]
    fn an_attache_refused_for_the_opinion_improves_relations_first_and_stops_after() {
        let accept = std::rc::Rc::new(std::cell::Cell::new(false));
        let a2 = accept.clone();
        let tools = Script {
            calls: Default::default(),
            world: spain_at_war(),
            answer: Box::new(move |a: &Value| {
                match text(&a["action"]) {
                "send_attache" if !a2.get() => Err(crate::error::Error::new("ai_would_refuse",
                    "the receiver's AI would refuse: acceptance -50; nothing was sent; opinion_gate 20: the receiver's opinion of us is under 20 (NAI.DIPLOMACY_ACCEPT_ATTACHE_OPINION_TRASHHOLD; below it its AI adds -100); improving relations raises it")),
                _ => Ok(json!({"receipt": {"status": "Verified"}})),
            }
            }),
        };
        let plan = json!({"volunteers": [{"id": "att", "target": "SPR", "side": ["fascism", "neutrality"],
            "kind": "attache", "why": "x"}]});
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.8.1").unwrap();
        let out = volunteers_step(&mut state, &tools, &plan, "l", t0).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("volunteers: improve_relations with SPR for the attaché att")
        );
        assert!(super::super::plan_manage::note_of(&state, "volunteers")
            .is_some_and(|n| n.contains("opinion_gate 20")));
        // asked again a week later; refused again, the improvement is not started twice
        assert_eq!(
            volunteers_step(&mut state, &tools, &plan, "l", t0 + 7 * DAY + 1).unwrap(),
            None
        );
        accept.set(true);
        let out = volunteers_step(&mut state, &tools, &plan, "l", t0 + 14 * DAY + 2).unwrap();
        assert_eq!(out.as_deref(), Some("volunteers: send_attache att to SPR"));
        let acts: Vec<String> = tools
            .calls
            .borrow()
            .iter()
            .map(|c| text(&c["action"]).to_string())
            .collect();
        assert_eq!(
            acts,
            [
                "send_attache",
                "improve_relations",
                "send_attache",
                "send_attache",
                "stop_improving_relations"
            ]
        );
    }

    #[test]
    fn refusals_retry_weekly_and_a_missing_route_monthly() {
        assert_eq!(retry_after("refused_by_game"), 7 * DAY);
        assert_eq!(retry_after("volunteers_unvalidated"), 30 * DAY);
    }

    /// engineer 231: a small game for the force: armies (home and abroad), the supply read's divisions, the
    /// commanders, the civil war, and the orders the force sends.
    struct Force {
        calls: std::cell::RefCell<Vec<(String, Value)>>,
        armies: std::cell::RefCell<Vec<Value>>,
        groups: std::cell::RefCell<Vec<Value>>,
        abroad: std::cell::RefCell<Vec<String>>,
        at_war: bool,
    }
    impl Force {
        fn new(at_war: bool) -> Self {
            Force {
                calls: Default::default(),
                armies: std::cell::RefCell::new(vec![
                    json!({"army": "Panzergruppe Ost", "army_group": null, "commander": "Heinz Guderian",
                        "division_count": 4, "divisions": ["p1", "p2", "p3", "m1"], "main_state": 64,
                        "battle_plan_orders": 0}),
                    json!({"army": "Armee Mitte", "army_group": null, "commander": "Günther von Kluge",
                        "division_count": 2, "divisions": ["i1", "i2"], "main_state": 66, "battle_plan_orders": 0}),
                ]),
                groups: Default::default(),
                abroad: Default::default(),
                at_war,
            }
        }
        fn names(&self) -> Vec<String> {
            self.calls
                .borrow()
                .iter()
                .map(|(n, a)| match n.as_str() {
                    "hoi4_diplomacy_act" => format!("{n}:{}", text(&a["action"])),
                    _ => n.clone(),
                })
                .collect()
        }
        fn army_mut<R>(&self, name: &str, f: impl FnOnce(&mut Value) -> R) -> Option<R> {
            self.armies
                .borrow_mut()
                .iter_mut()
                .find(|a| text(&a["army"]) == name)
                .map(f)
        }
    }
    impl Tools for Force {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            let ok = Ok(json!({"receipt": {"status": "Verified"}}));
            match name {
                "hoi4_armies" => {
                    let abroad: Vec<String> = strings(args, "abroad");
                    let rows: Vec<Value> = self
                        .armies
                        .borrow()
                        .iter()
                        .filter(|a| {
                            // the tool remembers the ids sent for the session (the send registers them)
                            a["abroad"].as_bool() != Some(true)
                                || strings(a, "divisions")
                                    .iter()
                                    .all(|d| abroad.contains(d) || self.abroad.borrow().contains(d))
                        })
                        .cloned()
                        .collect();
                    return Ok(
                        json!({"armies": rows, "army_groups": self.groups.borrow().clone()}),
                    );
                }
                "hoi4_supply" => {
                    let mut divs = Vec::new();
                    for a in self.armies.borrow().iter() {
                        for d in strings(a, "divisions") {
                            let t = if d.starts_with('p') {
                                "Panzer-Division"
                            } else if d.starts_with('m') {
                                "Infanterie-Division (mot.)"
                            } else {
                                "Infanterie-Division"
                            };
                            divs.push(json!({"id": d, "army": a["army"], "template": t}));
                        }
                    }
                    return Ok(json!({"divisions": divs}));
                }
                "hoi4_commanders" => {
                    return Ok(json!({"commanders": [
                    {"name": "Heinz Guderian", "assigned_to": {"kind": "army", "name": "Panzergruppe Ost"}},
                    {"name": "Ewald von Kleist", "assigned_to": null},
                    {"name": "Erich von Manstein", "assigned_to": null},
                    {"name": "Fedor von Bock", "assigned_to": null}]}))
                }
                "hoi4_diplomacy_countries" => {
                    return Ok(if self.at_war {
                        spain_at_war()
                    } else {
                        json!({"countries": [{"tag": "SPR", "ideology": "democratic", "states": 26, "at_war_with": []}]})
                    })
                }
                // builder 241: the war step's reads abroad (the Spanish map of `Spain`)
                "hoi4_states" | "hoi4_encirclement_candidates" => {
                    return Spain::new(None).call(name, args);
                }
                _ => {}
            }
            self.calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            match name {
                "hoi4_army_detach" => {
                    let pick = strings(args, "divisions");
                    self.army_mut(text(&args["army"]), |a| {
                        let left: Vec<String> = strings(a, "divisions")
                            .into_iter()
                            .filter(|d| !pick.contains(d))
                            .collect();
                        a["division_count"] = json!(left.len());
                        a["divisions"] = json!(left);
                    });
                    let n = self.armies.borrow().len() + 1;
                    self.armies.borrow_mut().push(json!({"army": format!("Army {n}"), "army_group": null,
                        "commander": null, "division_count": pick.len(), "divisions": pick, "main_state": 64,
                        "battle_plan_orders": 0}));
                    ok
                }
                "hoi4_army_rename" => {
                    let (from, to) = (
                        text(&args["army"]).to_string(),
                        text(&args["name"]).to_string(),
                    );
                    if self.army_mut(&from, |a| a["army"] = json!(to)).is_none() {
                        for g in self
                            .groups
                            .borrow_mut()
                            .iter_mut()
                            .filter(|g| text(&g["army_group"]) == from)
                        {
                            g["army_group"] = json!(to);
                        }
                        for a in self
                            .armies
                            .borrow_mut()
                            .iter_mut()
                            .filter(|a| text(&a["army_group"]) == from)
                        {
                            a["army_group"] = json!(to);
                        }
                    }
                    ok
                }
                "hoi4_army_commander" => {
                    let (army, g) = (text(&args["army"]).to_string(), args["general"].clone());
                    if self
                        .army_mut(&army, |a| a["commander"] = g.clone())
                        .is_none()
                    {
                        for x in self
                            .groups
                            .borrow_mut()
                            .iter_mut()
                            .filter(|x| text(&x["army_group"]) == army)
                        {
                            x["field_marshal"] = g.clone();
                        }
                    }
                    ok
                }
                "hoi4_army_group_create" => {
                    for n in strings(args, "armies") {
                        self.army_mut(&n, |a| a["army_group"] = json!("Army Group 1"));
                    }
                    self.groups.borrow_mut().push(
                        json!({"army_group": "Army Group 1", "field_marshal": null, "plan": []}),
                    );
                    ok
                }
                "hoi4_diplomacy_act" if text(&args["action"]) == "send_volunteers" => {
                    let army = text(&args["army"]).to_string();
                    let ids = self
                        .army_mut(&army, |a| {
                            a["abroad"] = json!(true);
                            a["main_state"] = json!(175);
                            strings(a, "divisions")
                        })
                        .unwrap_or_default();
                    self.abroad.borrow_mut().extend(ids.iter().cloned());
                    Ok(json!({"receipt": {"status": "Reached", "detail": {"sent": ids}}}))
                }
                "hoi4_army_front" | "hoi4_army_offensive" => {
                    self.army_mut(text(&args["army"]), |a| {
                        let n = a["battle_plan_orders"].as_u64().unwrap_or(0) + 1;
                        a["battle_plan_orders"] = json!(n);
                        a["planning"] = json!({"mean": 0.3});
                    });
                    ok
                }
                "hoi4_army_merge" => {
                    let src = text(&args["source"]).to_string();
                    self.armies.borrow_mut().retain(|a| text(&a["army"]) != src);
                    ok
                }
                "hoi4_army_plan" => {
                    let run = args["execute"].as_bool() == Some(true);
                    self.army_mut(text(&args["army"]), |a| a["plan_executing"] = json!(run));
                    ok
                }
                _ => ok,
            }
        }
    }

    fn force_plan() -> Value {
        json!({"volunteers": [{"id": "vol_spain", "target": "SPR", "side": ["fascism", "neutrality"], "kind": "land",
            "when": "date >= 1936.7.1", "until": "date >= 1939.4.1",
            "form": {"prepare": "date >= 1936.6.1", "templates": ["Panzer-Division"], "divisions": 1,
                "armies": [{"army": "Legion Condor", "general": ["Heinz Guderian", "Ewald von Kleist"]},
                           {"army": "Legion Condor II", "general": ["Erich von Manstein"]}],
                "group": {"name": "Condor", "field_marshal": ["Fedor von Bock"], "promote": true},
                "why": "x"}, "why": "x"}]})
    }

    fn run_days(
        state: &mut State,
        tools: &dyn Tools,
        plan: &Value,
        from: GameHour,
        days: i64,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for d in 0..days {
            let t = from + d * DAY + 1;
            state.clock = t;
            own(state, plan);
            if let Some(line) = volunteers_step(state, tools, plan, "l", t).unwrap() {
                out.push(line);
            }
        }
        out
    }

    #[test]
    fn a_force_is_raised_led_grouped_sent_once_and_fights_on_the_hosts_front() {
        let tools = Force::new(true);
        let plan = force_plan();
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        let lines = run_days(&mut state, &tools, &plan, t0, 60);
        let names = tools.names();
        assert_eq!(
            names[..18],
            [
                // raise both armies: one Panzer-Division each from Panzergruppe Ost, named at once
                "hoi4_army_detach",
                "hoi4_army_rename",
                "hoi4_army_detach",
                "hoi4_army_rename",
                // Guderian leads Panzergruppe Ost: Kleist is the first free one; Manstein for the second army
                "hoi4_army_commander",
                "hoi4_army_commander",
                // the group, its name, the promotion, the field marshal
                "hoi4_army_group_create",
                "hoi4_army_rename",
                "hoi4_general_trait",
                "hoi4_army_commander",
                // the war is on (1936.7.1): each army goes
                "hoi4_diplomacy_act:send_volunteers",
                "hoi4_diplomacy_act:send_volunteers",
                // arrived: each legion is an army of ours at war (builder 241): its front facing
                // the state it attacks and its offensive, then, planned, its execute
                "hoi4_army_front",
                "hoi4_army_offensive",
                "hoi4_army_plan",
                "hoi4_army_front",
                "hoi4_army_offensive",
                "hoi4_army_plan",
            ],
            "{lines:#?}"
        );
        let calls = tools.calls.borrow();
        assert_eq!(calls[0].1["army"], "Panzergruppe Ost");
        assert_eq!(
            calls[4].1,
            json!({"army": "Legion Condor", "general": "Ewald von Kleist",
            "request_id": calls[4].1["request_id"], "lease_token": "l"})
        );
        assert_eq!(calls[5].1["general"], "Erich von Manstein");
        assert_eq!(calls[7].1["name"], "Condor");
        assert_eq!(calls[8].1["promote"], json!(true));
        assert_eq!(calls[9].1["army"], "Condor");
        assert_eq!(calls[10].1["country"], "SPR");
        assert_eq!(calls[12].1["army"], "Legion Condor");
        assert_eq!(calls[12].1["against"], "?440");
        assert_eq!(calls[12].1["host"], "SPR");
        assert!(calls[13].1["target_provinces"].is_array());
        assert_eq!(calls[14].1["execute"], json!(true));
        assert_eq!(calls[15].1["army"], "Legion Condor II");
        assert_eq!(calls[17].1["execute"], json!(true));
        drop(calls);
        // the force's armies are its own: no other step may order them
        assert_eq!(
            state.op_owned.get("Legion Condor").map(String::as_str),
            Some("volunteers:vol_spain")
        );
        assert_eq!(
            state.op_owned.get("Condor").map(String::as_str),
            Some("volunteers:vol_spain")
        );
        // the general's choice says why the first one was passed over
        assert!(lines.iter().any(|l| l.contains("Ewald von Kleist")
            && l.contains("Heinz Guderian: leads Panzergruppe Ost")));
        // months at war: every order goes to a legion, through the war step (its answers to a
        // stall included), never to the group, a home army or by a card abroad
        let more = run_days(&mut state, &tools, &plan, t0 + 60 * DAY, 120);
        for (n, a) in tools.calls.borrow().iter().skip(18) {
            if n == "hoi4_wars" {
                continue; // a read
            }
            assert!(
                n.starts_with("hoi4_army_")
                    && text(&a["army"]).starts_with("Legion Condor")
                    && n != "hoi4_army_motorization",
                "{n} {a}: {more:#?}"
            );
        }
        // the recall names the divisions that left, then the armies are the plan's again
        let t1 = crate::plan_predicate::date_hour("1939.4.2").unwrap();
        let out = run_days(&mut state, &tools, &plan, t1, 2);
        assert!(
            out.iter().any(|l| l.contains("recall_volunteers")),
            "{out:?}"
        );
        let calls = tools.calls.borrow();
        let recall = &calls.last().unwrap().1;
        assert_eq!(recall["action"], "recall_volunteers");
        assert_eq!(recall["division_ids"], json!(["p1", "p2"]));
        drop(calls);
        // still the force's until it is merged back home
        state.op_owned.clear();
        own(&mut state, &plan);
        assert!(state.op_owned.contains_key("Legion Condor"));
        // home again (the game moved them back): each army merges into Panzergruppe Ost, then the force is released
        for a in tools.armies.borrow_mut().iter_mut() {
            a["abroad"] = json!(false);
        }
        let out = run_days(&mut state, &tools, &plan, t1 + 2 * DAY, 30);
        let merges: Vec<Value> = tools
            .calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == "hoi4_army_merge")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(merges.len(), 2, "{out:#?}");
        assert_eq!(merges[0]["source"], "Legion Condor");
        assert_eq!(merges[0]["target"], "Panzergruppe Ost");
        assert_eq!(merges[1]["source"], "Legion Condor II");
        assert!(state.done.contains_key("volreleased:vol_spain"), "{out:#?}");
        state.op_owned.clear();
        own(&mut state, &plan);
        assert!(state.op_owned.is_empty());
    }

    #[test]
    fn the_land_send_asks_for_air_volunteers_when_an_air_row_follows_it() {
        // builder 234 (e234/AIR-STATE.md): the permission to rebase our wings to the host's bases is the send dialog's
        // "Send Air Volunteers" box; pr193a sent both legions without it
        let tools = Force::new(true);
        let mut plan = force_plan();
        plan["volunteers"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "vol_spain_air", "target": "SPR",
            "kind": "air", "after": "vol_spain", "air": {"missions": ["air_superiority", "cas"]}}));
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        run_days(&mut state, &tools, &plan, t0, 40);
        let sends: Vec<Value> = tools
            .calls
            .borrow()
            .iter()
            .filter(|(n, a)| n == "hoi4_diplomacy_act" && a["action"] == "send_volunteers")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(sends.len(), 2, "{sends:?}");
        // asked once, with the first send: the permission stands for the war
        assert_eq!(sends[0]["air"], json!(true));
        assert!(sends[1].get("air").is_none(), "{sends:?}");
        // without an air row nothing is asked
        let tools = Force::new(true);
        let mut state = State::default();
        run_days(&mut state, &tools, &force_plan(), t0, 40);
        assert!(tools
            .calls
            .borrow()
            .iter()
            .all(|(_, a)| a.get("air").is_none()));
    }

    #[test]
    fn a_force_waits_for_the_war_and_never_asks_the_game_before_it() {
        let tools = Force::new(false);
        let plan = force_plan();
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        run_days(&mut state, &tools, &plan, t0, 60);
        let names = tools.names();
        assert!(
            !names.iter().any(|n| n.contains("send_volunteers")),
            "{names:?}"
        );
        // raised and led while it waits
        assert_eq!(
            names.iter().filter(|n| *n == "hoi4_army_commander").count(),
            3,
            "{names:?}"
        );
        assert!(super::super::plan_manage::note_of(&state, "volunteers")
            .is_some_and(|n| n.contains("at war with nobody")));
    }

    #[test]
    fn a_refused_field_marshal_step_is_tried_three_times_then_the_group_goes_on_without_one() {
        let mut state = State::default();
        assert!(!give_up(&mut state, "v", 0));
        assert!(!give_up(&mut state, "v", DAY));
        assert!(!state.done.contains_key("volfm:v"));
        assert!(give_up(&mut state, "v", 2 * DAY));
        assert!(state.done.contains_key("volfm:v"));
        assert!(!give_up(&mut state, "w", 0), "counted per row");
    }

    #[test]
    fn every_request_id_the_step_makes_passes_the_servers_rule() {
        // the server's rule (launch/macos/journal.rs valid_id)
        let valid = |id: &str| {
            !id.is_empty()
                && id.len() <= 96
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
        };
        let now = 60764272.to_string();
        let long =
            "Panzerarmee Weißrussland (Süd), 2./3. Abteilung & Kampfgruppe \"Nord\" ".repeat(3);
        for name in [
            "Legion Condor",
            "Legion Condor II",
            "Armee Weißrussland",
            "Panzergruppe Süd",
            "Army 1/2, 'Nord' (Ost)!",
            "?440",
            "",
            long.as_str(),
        ] {
            for id in [
                rid(&["vol-send", "vol_spain_land", name, &now]),
                rid(&["vol", "recall_volunteers", name, &now]),
                rid(&["vol-improve", name, &now]),
            ] {
                assert!(valid(&id), "{name:?} -> {id:?}");
                assert!(id.ends_with(&now), "the unique hour stays: {id}");
            }
        }
        assert_eq!(
            rid(&["vol-send", "vol_spain_land", "Legion Condor", "60764272"]),
            "vol-send-vol_spain_land-Legion_Condor-60764272"
        );
        assert_ne!(
            rid(&["vol-send", "v", "Legion Condor", "1"]),
            rid(&["vol-send", "v", "Legion Condor II", "1"])
        );
    }

    #[test]
    fn a_send_the_server_calls_invalid_is_stopped_once_not_retried() {
        // live d231a: send_volunteers refused 'invalid_arguments (Invalid request_id)' 16 times
        struct Bad(Force);
        impl Tools for Bad {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                if name == "hoi4_diplomacy_act" {
                    self.0
                        .calls
                        .borrow_mut()
                        .push((name.to_string(), args.clone()));
                    return Err(crate::error::Error::new(
                        "invalid_arguments",
                        "Invalid request_id",
                    ));
                }
                self.0.call(name, args)
            }
        }
        let tools = Bad(Force::new(true));
        let plan = force_plan();
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        run_days(&mut state, &tools, &plan, t0, 150);
        let sends = tools
            .0
            .names()
            .iter()
            .filter(|n| n.contains("send_volunteers"))
            .count();
        assert_eq!(
            sends,
            2,
            "one try per army, then stopped: {:?}",
            tools.0.names()
        );
        assert!(state
            .done
            .keys()
            .any(|k| k.starts_with("volfault:vol_spain:send:")));
    }

    /// builder 271: the tool answer of every air send in pr6a (16) and pr6b (7): the module refused
    /// flag 4 before posting (pr6a/decisions.jsonl 1936.07.22, game-actions in_process_refused).
    fn pr6a_air_refusal() -> crate::error::Error {
        crate::error::Error::new(
            "action_unconfirmed",
            "Input may have been sent but its effect was not observed; the request is closed, is never replayed and blocks nothing. Read the state again and send a fresh request only if the effect is absent; cause=in_process_refused: the module did not post: diplomacy ops take flag 0 (post), 2 (check only) or 3 (check and the acceptance) and no obj2 or provs; readback=state neither reached the target nor stayed unchanged",
        )
    }

    /// A Force whose air sends fail with `err` (built per call); plain sends go through.
    struct AirRefused(Force, fn() -> crate::error::Error);
    impl Tools for AirRefused {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if name == "hoi4_diplomacy_act" && args["air"] == json!(true) {
                self.0
                    .calls
                    .borrow_mut()
                    .push((name.to_string(), args.clone()));
                return Err((self.1)());
            }
            self.0.call(name, args)
        }
    }

    fn air_plan() -> Value {
        let mut plan = force_plan();
        plan["volunteers"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "vol_spain_air", "target": "SPR",
            "kind": "air", "after": "vol_spain", "air": {"missions": ["air_superiority", "cas"]}}));
        plan
    }

    fn sends(tools: &Force) -> Vec<Value> {
        tools
            .calls
            .borrow()
            .iter()
            .filter(|(n, a)| n == "hoi4_diplomacy_act" && a["action"] == "send_volunteers")
            .map(|(_, a)| a.clone())
            .collect()
    }

    #[test]
    fn a_refused_air_send_is_followed_at_once_by_the_plain_send_and_never_asked_again() {
        // pr6a/pr6b: every send carried air:true and the module refused it; nothing left for Spain
        let tools = AirRefused(Force::new(true), pr6a_air_refusal);
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        run_days(&mut state, &tools, &air_plan(), t0, 150);
        let sends = sends(&tools.0);
        // one air ask, refused; the plain send of the same army right after; the second legion plain
        assert_eq!(sends.len(), 3, "{sends:?}");
        assert_eq!(sends[0]["air"], json!(true));
        assert_eq!(sends[1]["army"], sends[0]["army"]);
        assert!(sends[1].get("air").is_none(), "{sends:?}");
        assert_ne!(sends[1]["request_id"], sends[0]["request_id"]);
        assert!(sends[2].get("air").is_none(), "{sends:?}");
        assert_eq!(sends.iter().filter(|a| a["air"] == json!(true)).count(), 1);
        assert!(state.done.contains_key("volairoff:vol_spain"));
        // both legions left
        assert_eq!(
            state
                .done
                .keys()
                .filter(|k| k.starts_with("volsent:vol_spain:"))
                .count(),
            2,
            "{:?}",
            state.done.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn an_air_send_of_unknown_outcome_turns_air_off_and_the_next_try_is_plain() {
        // a send the game may have taken is not sent again at once; the step's next try goes plain
        fn unknown() -> crate::error::Error {
            crate::error::Error::new(
                "action_unconfirmed",
                "readback=state neither reached the target nor stayed unchanged",
            )
        }
        let tools = AirRefused(Force::new(true), unknown);
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        run_days(&mut state, &tools, &air_plan(), t0, 150);
        let sends = sends(&tools.0);
        assert_eq!(
            sends.iter().filter(|a| a["air"] == json!(true)).count(),
            1,
            "{sends:?}"
        );
        assert_eq!(sends.len(), 3, "{sends:?}");
        assert_eq!(
            state
                .done
                .keys()
                .filter(|k| k.starts_with("volsent:vol_spain:"))
                .count(),
            2
        );
    }

    #[test]
    fn an_air_send_the_server_calls_invalid_does_not_stop_the_land_send() {
        // a tool fault on the air ask (e.g. an older server without `air`) once stopped the army for good
        fn invalid() -> crate::error::Error {
            crate::error::Error::new("invalid_arguments", "unknown argument air")
        }
        let tools = AirRefused(Force::new(true), invalid);
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        run_days(&mut state, &tools, &air_plan(), t0, 150);
        assert!(!state.done.keys().any(|k| k.starts_with("volfault:")));
        assert_eq!(
            state
                .done
                .keys()
                .filter(|k| k.starts_with("volsent:vol_spain:"))
                .count(),
            2
        );
    }

    /// builder 285, pr7b: the host's war ends after the first legion went (Legion Condor sent
    /// 1938.11.18, the game brought it home 1938.12.20-1939.01.03); `peace` turns the war off after
    /// the first send; `blind` makes the countries read fail (an empty list).
    struct WarEnds {
        f: Force,
        peace: std::cell::Cell<bool>,
        blind: bool,
    }
    impl Tools for WarEnds {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if name == "hoi4_diplomacy_countries" && self.blind && self.peace.get() {
                return Err(crate::error::Error::new("read_failed", "no read"));
            }
            if name == "hoi4_diplomacy_countries" && self.peace.get() {
                return Ok(
                    json!({"countries": [{"tag": "SPR", "ideology": "fascism", "states": 30, "at_war_with": []}]}),
                );
            }
            let out = self.f.call(name, args);
            if name == "hoi4_diplomacy_act" && args["action"] == "send_volunteers" && out.is_ok() {
                self.peace.set(true);
                // the game brings the volunteers home when the war ends
                for a in self.f.armies.borrow_mut().iter_mut() {
                    a["abroad"] = json!(false);
                }
            }
            out
        }
    }

    #[test]
    fn a_host_war_that_ends_before_the_second_legion_went_gives_the_force_back() {
        let tools = WarEnds {
            f: Force::new(true),
            peace: Default::default(),
            blind: false,
        };
        let plan = force_plan();
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        let out = run_days(&mut state, &tools, &plan, t0, 120);
        let names = tools.f.names();
        // one legion went; the second is never sent into a war that is over, and no recall is asked
        assert_eq!(
            names
                .iter()
                .filter(|n| n.contains("send_volunteers"))
                .count(),
            1,
            "{names:?}"
        );
        assert!(!names.iter().any(|n| n.contains("recall_volunteers")));
        assert!(
            out.iter().any(|l| l.contains("war is over")
                && l.contains("Legion Condor II never sent, dissolved into its home army: true")),
            "{out:#?}"
        );
        // both armies merge back into the army they were raised from (pr7b: Legion Condor II idle
        // in state 67 with no order for the rest of the leg)
        let merges: Vec<Value> = tools
            .f
            .calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == "hoi4_army_merge")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(merges.len(), 2, "{out:#?}");
        assert!(merges.iter().all(|m| m["target"] == "Panzergruppe Ost"));
        assert!(state.done.contains_key("volreleased:vol_spain"), "{out:#?}");
    }

    #[test]
    fn a_failed_countries_read_is_no_peace() {
        let tools = WarEnds {
            f: Force::new(true),
            peace: Default::default(),
            blind: true,
        };
        let plan = force_plan();
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        run_days(&mut state, &tools, &plan, t0, 120);
        assert!(!state.done.contains_key("volrecalled:vol_spain"));
        assert!(!tools.f.names().iter().any(|n| n == "hoi4_army_merge"));
    }

    /// builder 285b: pr9b's turns around Legion Condor II, one fault each.
    struct Pr9b {
        f: Force,
        /// the general the player put on an army once it has the plan's name (pr9b: Kleist on Condor II)
        player: Option<(&'static str, &'static str)>,
        /// hoi4_army_commander for this army does not apply (pr9b 12.29: NotApplied)
        not_applied: Option<&'static str>,
        /// the game refuses a send while a legion is abroad (the cap)
        cap: bool,
    }
    impl Tools for Pr9b {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if name == "hoi4_army_commander" && Some(text(&args["army"])) == self.not_applied {
                self.f
                    .calls
                    .borrow_mut()
                    .push((name.to_string(), args.clone()));
                return Err(crate::error::Error::new(
                    "action_not_applied",
                    "The action did not reach its target (NotApplied); game state now: {\"army\":\"Legion Condor II\",\"commander\":null}",
                ));
            }
            if self.cap
                && name == "hoi4_diplomacy_act"
                && args["action"] == "send_volunteers"
                && !self.f.abroad.borrow().is_empty()
            {
                self.f
                    .calls
                    .borrow_mut()
                    .push((name.to_string(), args.clone()));
                return Err(crate::error::Error::new(
                    "refused_by_game",
                    "the game's own check refused this volunteer action now (cap)",
                ));
            }
            let out = self.f.call(name, args);
            if let Some((army, general)) = self.player {
                self.f.army_mut(army, |a| {
                    if a["commander"].is_null() {
                        a["commander"] = json!(general);
                    }
                });
            }
            out
        }
    }

    fn pr9b(
        player: Option<(&'static str, &'static str)>,
        not_applied: Option<&'static str>,
        cap: bool,
    ) -> Pr9b {
        Pr9b {
            f: Force::new(true),
            player,
            not_applied,
            cap,
        }
    }

    fn commander_calls(f: &Force) -> Vec<(String, String)> {
        f.calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == "hoi4_army_commander")
            .map(|(_, a)| {
                (
                    text(&a["army"]).to_string(),
                    text(&a["general"]).to_string(),
                )
            })
            .collect()
    }

    fn sent_armies(f: &Force) -> Vec<String> {
        f.calls
            .borrow()
            .iter()
            .filter(|(n, a)| n == "hoi4_diplomacy_act" && a["action"] == "send_volunteers")
            .map(|(_, a)| text(&a["army"]).to_string())
            .collect()
    }

    #[test]
    fn a_legion_the_player_already_led_keeps_its_general_and_goes() {
        // pr9b: Kleist (the player's choice) on Legion Condor II was replaced by Paulus, which
        // took Paulus off Legion Condor and failed; the send waited for it until the war ended
        let tools = pr9b(Some(("Legion Condor II", "Ewald von Kleist")), None, false);
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        let out = run_days(&mut state, &tools, &force_plan(), t0, 60);
        let calls = commander_calls(&tools.f);
        assert!(
            !calls.iter().any(|(a, _)| a == "Legion Condor II"),
            "{calls:?}"
        );
        assert_eq!(
            sent_armies(&tools.f),
            ["Legion Condor II", "Legion Condor"],
            "{out:#?}"
        );
    }

    #[test]
    fn a_general_of_the_force_is_never_taken_for_its_other_legion() {
        // pr9b 12.29: Paulus led Legion Condor abroad and read as unassigned; he was given to
        // Legion Condor II. Here both lists name Kleist: the second legion takes the next one
        let tools = pr9b(None, None, false);
        let mut plan = force_plan();
        plan["volunteers"][0]["form"]["armies"][1]["general"] =
            json!(["Ewald von Kleist", "Erich von Manstein"]);
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        run_days(&mut state, &tools, &plan, t0, 60);
        let calls = commander_calls(&tools.f);
        assert!(
            calls.contains(&("Legion Condor".into(), "Ewald von Kleist".into())),
            "{calls:?}"
        );
        assert!(
            calls.contains(&("Legion Condor II".into(), "Erich von Manstein".into())),
            "{calls:?}"
        );
        assert!(
            !calls.contains(&("Legion Condor II".into(), "Ewald von Kleist".into())),
            "{calls:?}"
        );
    }

    #[test]
    fn a_general_that_does_not_apply_is_not_asked_again_and_the_legion_goes_at_once() {
        let tools = pr9b(None, Some("Legion Condor II"), false);
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        let out = run_days(&mut state, &tools, &force_plan(), t0, 60);
        let calls = commander_calls(&tools.f);
        // asked once (Manstein is the list's only name): no retry, no churn
        assert_eq!(
            calls
                .iter()
                .filter(|(a, _)| a == "Legion Condor II")
                .count(),
            1,
            "{calls:?}"
        );
        assert_eq!(
            sent_armies(&tools.f),
            ["Legion Condor", "Legion Condor II"],
            "{out:#?}"
        );
        // the send never waited for a general (no week's wait started)
        assert!(!state.done.contains_key("volfirst:vol_spain"), "{out:#?}");
    }

    #[test]
    fn a_legion_the_cap_refuses_is_dissolved_into_its_home_army_at_once() {
        let tools = pr9b(None, None, true);
        let mut state = State::default();
        let t0 = crate::plan_predicate::date_hour("1936.6.1").unwrap();
        let out = run_days(&mut state, &tools, &force_plan(), t0, 60);
        let line = out
            .iter()
            .find(|l| l.contains("cannot be sent"))
            .unwrap_or_else(|| panic!("{out:#?}"));
        assert!(
            line.contains("Legion Condor II") && line.contains("Panzergruppe Ost"),
            "{line}"
        );
        let merges: Vec<(String, Value)> = tools
            .f
            .calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == "hoi4_army_merge")
            .cloned()
            .collect();
        assert_eq!(merges.len(), 1, "{merges:?}");
        assert_eq!(merges[0].1["source"], "Legion Condor II");
        // asked once, never again
        assert_eq!(sent_armies(&tools.f).len(), 2);
    }

    #[test]
    fn the_hosts_enemy_is_the_side_at_war_with_it() {
        assert_eq!(enemy_of("SPR", &spain_at_war()).as_deref(), Some("?440"));
        assert_eq!(enemy_of("?440", &spain_at_war()).as_deref(), Some("SPR"));
        assert_eq!(enemy_of("SOV", &spain_at_war()), None);
    }

    /// builder 241: the force as pr193a read it after its arrival (state/1936.08.12.20.json: Legion
    /// Condor and Legion Condor II, one Panzer-Division each, under Kleist and Paulus, in Galicia
    /// (171), no army group, organisation 23.33, supply 81-87%), on a small Spanish map: the
    /// Nationalists (SPR, the host) hold Galicia, Leon, Valladolid, Burgos and Western Aragon; the
    /// Republic (?440) holds Guadalajara (SPR's, taken) and its own Eastern Aragon and Catalonia.
    struct Spain {
        calls: std::cell::RefCell<Vec<(String, Value)>>,
        armies: std::cell::RefCell<Vec<Value>>,
        groups: std::cell::RefCell<Vec<Value>>,
        /// the organisation every division reads (the war's wear)
        org: std::cell::Cell<f64>,
        /// every front order comes back diverged (live1206: Legion Condor's front try)
        front_fails: std::cell::Cell<bool>,
    }
    impl Spain {
        fn new(group: Option<&str>) -> Self {
            let army = |name: &str, general: &str, div: &str| {
                json!({"army": name, "army_group": group, "commander": general, "division_count": 1,
                    "divisions": [div], "main_state": 171, "states": {"171": 1}, "battle_plan_orders": 0,
                    "plan_executing": false, "planning": {"mean": 0.0}, "motorization": 0})
            };
            Spain {
                calls: Default::default(),
                armies: std::cell::RefCell::new(vec![
                    army("Legion Condor", "Ewald von Kleist", "00000033:00000005"),
                    army("Legion Condor II", "Friedrich Paulus", "00000033:00000006"),
                    json!({"army": "Armee Mitte", "army_group": "Army Group 1", "commander": "Günther von Kluge",
                        "division_count": 20, "divisions": [], "main_state": 64, "states": {"64": 20},
                        "battle_plan_orders": 0, "plan_executing": false}),
                ]),
                groups: std::cell::RefCell::new(match group {
                    Some(g) => vec![
                        json!({"army_group": g, "field_marshal": "Wilhelm Ritter von Leeb", "plan": []}),
                    ],
                    None => vec![],
                }),
                org: std::cell::Cell::new(23.33),
                front_fails: std::cell::Cell::new(false),
            }
        }
        fn army_mut(&self, name: &str, f: impl FnOnce(&mut Value)) {
            if let Some(a) = self
                .armies
                .borrow_mut()
                .iter_mut()
                .find(|a| text(&a["army"]) == name)
            {
                f(a)
            }
        }
        fn orders(&self) -> Vec<(String, Value)> {
            self.calls.borrow().clone()
        }
    }
    /// (state, owner, controller, x, z, provinces)
    type MapState = (i64, &'static str, &'static str, f64, f64, [i64; 3]);
    const SPAIN: [MapState; 8] = [
        (171, "SPR", "SPR", 100.0, 500.0, [758, 6955, 11692]),
        (174, "SPR", "SPR", 200.0, 500.0, [3859, 6936, 9870]),
        (791, "SPR", "SPR", 250.0, 450.0, [6936, 3887, 9871]),
        (176, "SPR", "SPR", 300.0, 520.0, [3887, 9872, 9873]),
        (166, "SPR", "SPR", 420.0, 470.0, [7213, 948, 813]),
        (793, "SPR", "?440", 330.0, 380.0, [11870, 888, 942]),
        (794, "?440", "?440", 520.0, 470.0, [6879, 9757, 9785]),
        (165, "?440", "?440", 600.0, 500.0, [9852, 9933, 11742]),
    ];
    impl Tools for Spain {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            let ok = Ok(json!({"receipt": {"status": "Verified"}}));
            match name {
                "hoi4_armies" => {
                    return Ok(json!({"armies": self.armies.borrow().clone(),
                        "army_groups": self.groups.borrow().clone(), "unassigned": []}))
                }
                "hoi4_supply" => {
                    let org = self.org.get();
                    let mut armies = Vec::new();
                    let mut divs = Vec::new();
                    for a in self.armies.borrow().iter() {
                        armies.push(json!({"army": a["army"], "organisation_mean": org,
                            "supply_percent_mean": 87.0}));
                        for d in strings(a, "divisions") {
                            divs.push(json!({"id": d, "army": a["army"], "template": "Panzer-Division",
                                "organisation": org, "supply": 87.0, "province": 758, "state": a["main_state"]}));
                        }
                    }
                    return Ok(json!({"armies": armies, "divisions": divs}));
                }
                "hoi4_diplomacy_countries" => return Ok(spain_at_war()),
                "hoi4_commanders" => {
                    return Ok(json!({"commanders": [
                        {"name": "Wilhelm Ritter von Leeb", "assigned_to": null}]}))
                }
                "hoi4_states" => {
                    let q = text(&args["query"]).to_string();
                    let row = |st: &MapState| {
                        json!({"state_id": st.0, "owner": st.1, "controller": st.2, "x": st.3, "z": st.4,
                            "provinces_held_by_others": [],
                            "provinces": st.5.iter().enumerate().map(|(k, p)| json!({"province": p,
                                "controller": st.2, "x": st.3 + 10.0 * k as f64, "z": st.4})).collect::<Vec<_>>()})
                    };
                    let rows: Vec<Value> = SPAIN
                        .iter()
                        .filter(|st| st.1 == q || st.2 == q || st.0.to_string() == q)
                        .map(row)
                        .collect();
                    return Ok(json!({"states": rows}));
                }
                "hoi4_encirclement_candidates" => {
                    self.calls
                        .borrow_mut()
                        .push((name.to_string(), args.clone()));
                    return Ok(json!({"pockets": []}));
                }
                _ => {}
            }
            self.calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            let army = text(&args["army"]).to_string();
            if name == "hoi4_army_front" && self.front_fails.get() {
                return Err(crate::error::Error::new(
                    "action_diverged",
                    "The action did not reach its target (Diverged)",
                ));
            }
            // an order to the army group reaches every army in it (the group's battle plan)
            let members: Vec<String> = self
                .armies
                .borrow()
                .iter()
                .filter(|a| text(&a["army_group"]) == army)
                .map(|a| text(&a["army"]).to_string())
                .collect();
            if !members.is_empty() {
                for m in &members {
                    match name {
                        "hoi4_army_front" => self.army_mut(m, |a| {
                            a["battle_plan_orders"] = json!(1);
                            a["planning"] = json!({"mean": 0.05});
                        }),
                        "hoi4_army_offensive" => self.army_mut(m, |a| {
                            a["battle_plan_orders"] = json!(2);
                            a["planning"] = json!({"mean": 0.3});
                        }),
                        "hoi4_army_plan" => {
                            let run = args["execute"].as_bool() == Some(true);
                            self.army_mut(m, |a| a["plan_executing"] = json!(run));
                        }
                        _ => {}
                    }
                }
                if name == "hoi4_army_front" {
                    for g in self.groups.borrow_mut().iter_mut() {
                        if text(&g["army_group"]) == army {
                            g["plan"] = json!([{"kind": "front"}]);
                        }
                    }
                }
                if matches!(
                    name,
                    "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_plan"
                ) {
                    return ok;
                }
            }
            match name {
                "hoi4_army_front" => {
                    self.army_mut(&army, |a| {
                        a["battle_plan_orders"] = json!(1);
                        a["planning"] = json!({"mean": 0.05});
                    });
                    ok
                }
                "hoi4_army_offensive" => {
                    self.army_mut(&army, |a| {
                        a["battle_plan_orders"] = json!(2);
                        // planning grows to its cap while the lines stand
                        a["planning"] = json!({"mean": 0.3});
                    });
                    ok
                }
                "hoi4_army_plan" => {
                    let run = args["execute"].as_bool() == Some(true);
                    self.army_mut(&army, |a| a["plan_executing"] = json!(run));
                    ok
                }
                "hoi4_army_group_create" => {
                    for n in strings(args, "armies") {
                        self.army_mut(&n, |a| a["army_group"] = json!("Army Group 2"));
                    }
                    self.groups.borrow_mut().push(
                        json!({"army_group": "Army Group 2", "field_marshal": null, "plan": []}),
                    );
                    ok
                }
                "hoi4_army_rename" => {
                    let to = text(&args["name"]).to_string();
                    for g in self.groups.borrow_mut().iter_mut() {
                        if text(&g["army_group"]) == army {
                            g["army_group"] = json!(to);
                        }
                    }
                    for a in self.armies.borrow_mut().iter_mut() {
                        if text(&a["army_group"]) == army {
                            a["army_group"] = json!(to);
                        }
                    }
                    ok
                }
                "hoi4_army_commander" => {
                    for g in self.groups.borrow_mut().iter_mut() {
                        if text(&g["army_group"]) == army {
                            g["field_marshal"] = args["general"].clone();
                        }
                    }
                    ok
                }
                _ => ok,
            }
        }
    }

    /// The film plan's land row as pr193a ran it (e233/film-b385ba43d7a2), with the war rules every
    /// army of ours fights by; `group` keeps or drops the army group of `form`.
    fn spain_plan(group: bool) -> Value {
        let mut form = json!({"prepare": "date >= 1936.6.1", "templates": ["Panzer-Division"], "divisions": 1,
            "armies": [{"army": "Legion Condor", "general": ["Ewald von Kleist"]},
                       {"army": "Legion Condor II", "general": ["Erich von Manstein", "Friedrich Paulus"]}],
            "why": "x"});
        if group {
            form["group"] = json!({"name": "Condor", "field_marshal": ["Wilhelm Ritter von Leeb"], "promote": true});
        }
        json!({"war": {"enemies": ["POL"], "axes": [[64, 10]], "motorization": 1, "execution": "careful",
                "min_army": 6},
            "volunteers": [{"id": "vol_spain_land", "target": "SPR", "side": ["fascism", "neutrality"],
                "kind": "land", "when": "date >= 1936.7.1", "until": "date >= 1939.5.1", "form": form, "why": "x"}]})
    }

    /// The force's memory as pr193a left it: raised, led, grouped and sent (1936.07.21 and 07.24).
    fn sent_state(group: bool) -> (State, GameHour) {
        let mut state = State::default();
        let sent = crate::plan_predicate::date_hour("1936.7.21").unwrap();
        for (k, v) in [
            ("voldonor:Legion Condor:Panzergruppe Ost", sent),
            ("voldonor:Legion Condor II:Panzergruppe Ost", sent),
            ("volgen:Legion Condor", sent),
            ("volgen:Legion Condor II", sent),
            ("volid:vol_spain_land:00000033:00000005", sent),
            ("volid:vol_spain_land:00000033:00000006", sent + 3 * DAY),
            ("volsent:vol_spain_land:Legion Condor", sent),
            ("volsent:vol_spain_land:Legion Condor II", sent + 3 * DAY),
        ] {
            state.done.insert(k.to_string(), v);
        }
        if group {
            for k in [
                "volgroup:vol_spain_land",
                "volfm:vol_spain_land",
                "volprom:Wilhelm Ritter von Leeb",
            ] {
                state.done.insert(k.to_string(), sent);
            }
        }
        state
            .manage
            .volunteer_side
            .insert("vol_spain_land".into(), "SPR".into());
        (state, sent)
    }

    #[test]
    fn an_army_abroad_gets_its_orders_from_the_war_step_each_pass() {
        // pr193a: after the arrival (1936.08.05) the old step drew one front and sent 'executes its
        // front' six times by a card the bar never showed; the legions stood still, fought one
        // battle in five months, and Kleist's and Paulus's skill never moved. Now each legion is an
        // army of ours at war: a front facing the state it attacks, its offensive, the planning
        // wait, the execute; tired, it rests; recovered, it attacks again. (A force formed in one
        // army group fights as the group's one battle plan: the test below.)
        let tools = Spain::new(None);
        let plan = spain_plan(false);
        let (mut state, sent) = sent_state(false);
        let t0 = sent + 20 * DAY; // 1936.08.10: both arrived (ARRIVAL 16 days)
        let mut acted = Vec::new();
        for d in 0..6 {
            let t = t0 + d * DAY + 1;
            state.clock = t;
            own(&mut state, &plan);
            let out = volunteers_step(&mut state, &tools, &plan, "l", t).unwrap();
            acted.push(out);
        }
        let orders: Vec<(String, Value)> = tools
            .orders()
            .into_iter()
            .filter(|(n, _)| n != "hoi4_encirclement_candidates")
            .collect();
        let of = |army: &str, tool: &str| -> Vec<Value> {
            orders
                .iter()
                .filter(|(n, a)| n == tool && a["army"] == army)
                .map(|(_, a)| a.clone())
                .collect()
        };
        for army in ["Legion Condor", "Legion Condor II"] {
            // the front: the host's side of the border, facing the state it attacks, by command
            let fronts = of(army, "hoi4_army_front");
            assert_eq!(fronts.len(), 1, "{army}: {orders:#?}");
            assert_eq!(fronts[0]["host"], "SPR");
            assert_eq!(fronts[0]["against"], "?440");
            let target = fronts[0]["state_id"].as_i64().unwrap();
            assert!([793, 794, 165].contains(&target), "{target}");
            // the offensive into it: its provinces the Republic holds, by command (no card abroad)
            let offensives = of(army, "hoi4_army_offensive");
            assert_eq!(offensives.len(), 1, "{army}: {orders:#?}");
            assert_eq!(offensives[0]["state_id"], target);
            let line = &offensives[0]["target_provinces"];
            let want: Vec<i64> = SPAIN.iter().find(|s| s.0 == target).unwrap().5.to_vec();
            assert_eq!(line, &json!(want), "{army}");
            // planned, then executed once
            let plans = of(army, "hoi4_army_plan");
            assert_eq!(plans.len(), 1, "{army}: {orders:#?}");
            assert_eq!(plans[0]["execute"], json!(true));
        }
        // nothing that needs the card or names our own war: no trucks, no execution mode, no
        // order for an army at home
        assert!(
            orders.iter().all(|(n, a)| n != "hoi4_army_motorization"
                && a.get("mode").is_none()
                && a["army"] != "Armee Mitte"),
            "{orders:#?}"
        );
        // the encirclement search ran on the host's side of the map
        let pockets: Vec<Value> = tools
            .orders()
            .into_iter()
            .filter(|(n, _)| n == "hoi4_encirclement_candidates")
            .map(|(_, a)| a)
            .collect();
        assert!(!pockets.is_empty());
        assert_eq!(pockets[0]["host"], "SPR");
        assert_eq!(pockets[0]["enemy"], json!(["?440"]));
        // every pass until both execute gave an order (never idle), one order of the war step each
        let busy = acted.iter().take_while(|o| o.is_some()).count();
        assert!(busy >= 4, "{acted:#?}");
        assert!(
            acted
                .iter()
                .flatten()
                .all(|l| l.contains("in SPR's war: war ")),
            "{acted:#?}"
        );
        // worn down (organisation 23.33 -> 5): each legion stops to recover
        let n = tools.orders().len();
        tools.org.set(5.0);
        let t1 = t0 + 6 * DAY;
        for d in 0..6 {
            let t = t1 + d * DAY + 1;
            state.clock = t;
            volunteers_step(&mut state, &tools, &plan, "l", t).unwrap();
        }
        let rests: Vec<(String, Value)> = tools.orders()[n..]
            .iter()
            .filter(|(t, _)| t == "hoi4_army_plan")
            .cloned()
            .collect();
        assert_eq!(rests.len(), 2, "{rests:#?}");
        assert!(rests.iter().all(|(_, a)| a["execute"] == json!(false)));
        // recovered: both attack again
        let n = tools.orders().len();
        tools.org.set(23.33);
        let t2 = t1 + 6 * DAY;
        for d in 0..6 {
            let t = t2 + d * DAY + 1;
            state.clock = t;
            volunteers_step(&mut state, &tools, &plan, "l", t).unwrap();
        }
        let resumed: Vec<(String, Value)> = tools.orders()[n..]
            .iter()
            .filter(|(t, _)| t == "hoi4_army_plan")
            .cloned()
            .collect();
        assert_eq!(resumed.len(), 2, "{resumed:#?}");
        assert!(resumed.iter().all(|(_, a)| a["execute"] == json!(true)));
        // the plan's own war rules for our war are untouched
        assert!(state.war_host.is_none());
        assert!(!state.op_acting);
    }

    /// The land orders a force's armies or group can be given.
    const LAND: [&str; 4] = [
        "hoi4_army_front",
        "hoi4_army_offensive",
        "hoi4_army_plan",
        "hoi4_army_move",
    ];
    fn land(orders: &[(String, Value)]) -> Vec<(String, Value)> {
        orders
            .iter()
            .filter(|(n, _)| LAND.contains(&n.as_str()))
            .cloned()
            .collect()
    }

    /// seat 299 (live1206, 1936.10): Condor (Leeb) with Legion Condor and Legion Condor II stood
    /// in Spain with 0 battle plan orders for weeks: one front try diverged into a move, the other
    /// legion was sent 'move -> state 166' while it stood in 166. A force in one army group now
    /// fights as the group's one battle plan: front, offensive, execute, rest and back, no move.
    #[test]
    fn a_force_in_one_army_group_fights_as_one_battle_plan_under_its_field_marshal() {
        let tools = Spain::new(Some("Condor"));
        let mut plan = spain_plan(true);
        plan["volunteers"][0]["war"] = json!({"objective": [794], "supply_floor": 20});
        let (mut state, sent) = sent_state(true);
        let t0 = sent + 20 * DAY;
        let mut acted = Vec::new();
        for d in 0..4 {
            let t = t0 + d * DAY + 1;
            state.clock = t;
            own(&mut state, &plan);
            acted.push(volunteers_step(&mut state, &tools, &plan, "l", t).unwrap());
        }
        let orders: Vec<(String, Value)> = tools
            .orders()
            .into_iter()
            .filter(|(n, _)| LAND.contains(&n.as_str()))
            .collect();
        let names: Vec<&str> = orders.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            ["hoi4_army_front", "hoi4_army_offensive", "hoi4_army_plan"],
            "{orders:#?} {acted:#?}"
        );
        // every order is the group's: one front on the host's side against its enemies
        assert!(orders.iter().all(|(_, a)| a["army"] == "Condor"), "{orders:#?}");
        assert_eq!(orders[0].1["host"], "SPR");
        assert_eq!(orders[0].1["against"], json!(["?440"]));
        // the offensive onto the row's objective, its provinces the Republic holds
        assert_eq!(orders[1].1["state_id"], 794);
        assert_eq!(orders[1].1["target_provinces"], json!([6879, 9757, 9785]));
        assert_eq!(orders[2].1["execute"], json!(true));
        // worn: the whole group rests with one order; the hold line names this pass's read
        let n = tools.orders().len();
        tools.org.set(5.0);
        let t1 = t0 + 4 * DAY;
        for d in 0..3 {
            let t = t1 + d * DAY + 1;
            state.clock = t;
            volunteers_step(&mut state, &tools, &plan, "l", t).unwrap();
        }
        let rests: Vec<(String, Value)> = land(&tools.orders()[n..]);
        assert_eq!(rests.len(), 1, "{rests:#?}");
        assert_eq!(rests[0].0, "hoi4_army_plan");
        assert_eq!(rests[0].1["army"], "Condor");
        assert_eq!(rests[0].1["execute"], json!(false));
        let hold = super::super::plan_manage::notes(&state)
            .get("hold:Condor")
            .cloned()
            .unwrap_or_default();
        assert!(
            hold.contains("gets no attack order") && hold.contains("organisation 5") && hold.contains("read 1936."),
            "{hold}"
        );
        // fresh again: the group's plan executes again, and the hold line says so
        let n = tools.orders().len();
        tools.org.set(23.33);
        let t2 = t1 + 3 * DAY;
        for d in 0..3 {
            let t = t2 + d * DAY + 1;
            state.clock = t;
            volunteers_step(&mut state, &tools, &plan, "l", t).unwrap();
        }
        let back: Vec<(String, Value)> = land(&tools.orders()[n..]);
        assert_eq!(back.len(), 1, "{back:#?}");
        assert_eq!(back[0].1["execute"], json!(true));
        let hold = super::super::plan_manage::notes(&state)["hold:Condor"].clone();
        assert!(hold.contains("holds nothing"), "{hold}");
        // never a move, never an order to one legion alone
        assert!(tools.orders().iter().all(|(n, a)| n != "hoi4_army_move"
            && !a["army"].as_str().is_some_and(|x| x.starts_with("Legion"))));
        assert!(state.war_move.is_empty());
    }

    #[test]
    fn no_home_lane_orders_an_army_that_stands_abroad() {
        // live1206 12:46: the plan released the force; mg merged Legion Condor into Legion Condor
        // II and so moved one toward Germany in the same second
        let (mut state, _) = sent_state(false);
        let abroad = abroad_armies(&state);
        assert_eq!(abroad.len(), 2, "{abroad:?}");
        let merge = json!({"source": "Legion Condor", "target": "Legion Condor II"});
        assert!(guard_abroad(&abroad, "hoi4_army_merge", &merge).is_some_and(|w| w.starts_with("army_abroad")));
        let into = json!({"source": "Armee Mitte", "target": "Legion Condor"});
        assert!(guard_abroad(&abroad, "hoi4_army_merge", &into).is_some());
        let mv = json!({"army": "Legion Condor II", "state_id": 64, "divisions": ["00000033:00000006"]});
        assert!(guard_abroad(&abroad, "hoi4_army_move", &mv).is_some());
        let ex = json!({"armies": ["Legion Condor"], "on": true});
        assert!(guard_abroad(&abroad, "hoi4_army_exercise", &ex).is_some());
        let home = json!({"army": "Armee Mitte", "state_id": 64});
        assert!(guard_abroad(&abroad, "hoi4_army_move", &home).is_none());
        // the executor's own act holds it for a home lane, and the force's own step passes
        struct Any;
        impl Tools for Any {
            fn call(&self, _: &str, _: &Value) -> Result<Value> {
                Ok(json!({"receipt": {"status": "Verified"}}))
            }
        }
        let (ok, why) = state.act(&Any, "l", "hoi4_army_merge", merge.clone(), "mg").unwrap();
        assert!(!ok && why.starts_with("army_abroad"), "{why}");
        let (ok, why) = own_act(&mut state, &Any, "l", "hoi4_army_merge", merge).unwrap();
        assert!(!why.starts_with("army_abroad"), "{why}");
        let _ = (ok, mv);
        // recalled: home again, the home lanes may order it
        state.done.insert("volrecalled:vol_spain_land".into(), 0);
        assert!(abroad_armies(&state).is_empty());
    }

    #[test]
    fn a_diverged_front_abroad_is_tried_again_and_never_turns_into_a_move() {
        // live1206: 'war move Legion Condor -> state 792 (front: action_diverged)', then weeks
        // with 0 battle plan orders in move mode
        let tools = Spain::new(None);
        tools.front_fails.set(true);
        let plan = spain_plan(false);
        let (mut state, sent) = sent_state(false);
        let t0 = sent + 20 * DAY;
        let mut acted = Vec::new();
        for d in 0..8 {
            let t = t0 + d * DAY + 1;
            state.clock = t;
            own(&mut state, &plan);
            acted.push(volunteers_step(&mut state, &tools, &plan, "l", t).unwrap());
        }
        let orders = land(&tools.orders());
        assert!(orders.iter().any(|(n, _)| n == "hoi4_army_front"), "{orders:#?}");
        assert!(orders.iter().all(|(n, _)| n != "hoi4_army_move"), "{orders:#?}");
        assert!(state.war_move.is_empty());
        assert!(
            acted
                .iter()
                .flatten()
                .any(|l| l.contains("a force abroad draws its front by command")),
            "{acted:#?}"
        );
    }

    #[test]
    fn a_force_abroad_holds_by_its_own_limits_and_our_war_keeps_its_own() {
        // the row's own supply floor (95) holds the group at the host's 87%; our war has none
        let tools = Spain::new(Some("Condor"));
        let mut plan = spain_plan(true);
        plan["volunteers"][0]["war"] = json!({"supply_floor": 95});
        let (mut state, sent) = sent_state(true);
        let t0 = sent + 20 * DAY;
        for d in 0..8 {
            let t = t0 + d * DAY + 1;
            state.clock = t;
            own(&mut state, &plan);
            volunteers_step(&mut state, &tools, &plan, "l", t).unwrap();
        }
        let names: Vec<String> = land(&tools.orders()).into_iter().map(|(n, _)| n).collect();
        // the front is drawn (no attack), no execute below the force's own floor
        assert_eq!(names, ["hoi4_army_front"], "{names:?}");
        let hold = super::super::plan_manage::notes(&state)["hold:Condor"].clone();
        assert!(hold.contains("supply 87%") && hold.contains("read 1936."), "{hold}");
        // our war's limits are untouched; `war.abroad` sets every force's, the row its own
        plan["war"]["abroad"] = json!({"supply_floor": 30, "fill_floor": 0.5});
        let force = super::super::Abroad {
            host: "SPR".into(),
            enemies: vec!["?440".into()],
            armies: ["Legion Condor".to_string()].into_iter().collect(),
            rules: plan["volunteers"][0]["war"].clone(),
        };
        let war = super::super::abroad_plan(&plan, &force)["war"].clone();
        assert_eq!(war["supply_floor"], 95);
        assert_eq!(war["fill_floor"], 0.5);
        assert!(war.get("abroad").is_none());
        assert!(plan["war"].get("supply_floor").is_none());
    }

    #[test]
    fn the_army_group_the_game_took_apart_on_arrival_is_formed_again_under_its_field_marshal() {
        // pr193a: Condor (Leeb) read no army group from 1936.08.05, when the legions stood in Galicia
        let tools = Spain::new(None);
        let plan = spain_plan(true);
        let (mut state, sent) = sent_state(true);
        let t0 = sent + 20 * DAY;
        for d in 0..3 {
            let t = t0 + d * DAY + 1;
            state.clock = t;
            own(&mut state, &plan);
            volunteers_step(&mut state, &tools, &plan, "l", t).unwrap();
        }
        let names: Vec<String> = tools.orders().iter().map(|(n, _)| n.clone()).collect();
        assert_eq!(
            names[..3],
            [
                "hoi4_army_group_create",
                "hoi4_army_rename",
                "hoi4_army_commander"
            ],
            "{names:?}"
        );
        let calls = tools.orders();
        assert_eq!(calls[1].1["name"], "Condor");
        assert_eq!(calls[2].1["army"], "Condor");
        assert_eq!(calls[2].1["general"], "Wilhelm Ritter von Leeb");
        // never more than FM_TRIES tries when the game refuses: here it did not, so none again
        let n = tools.orders().len();
        for d in 3..10 {
            let t = t0 + d * DAY + 1;
            state.clock = t;
            volunteers_step(&mut state, &tools, &plan, "l", t).unwrap();
        }
        assert!(tools.orders()[n..].iter().all(|(n, _)| ![
            "hoi4_army_group_create",
            "hoi4_army_commander"
        ]
        .contains(&n.as_str())));
    }

    #[test]
    fn the_force_abroad_and_our_war_keep_their_war_rules_apart() {
        let plan = spain_plan(false);
        let force = super::super::Abroad {
            host: "SPR".into(),
            enemies: vec!["?440".into()],
            armies: ["Legion Condor".to_string()].into_iter().collect(),
            rules: Value::Null,
        };
        let side = super::super::abroad_plan(&plan, &force);
        let war = &side["war"];
        assert_eq!(war["me"], "SPR");
        assert_eq!(war["enemies"], json!(["?440"]));
        assert_eq!(war["min_army"], 1);
        assert_eq!(war["supply_relief"], json!(false));
        for k in ["axes", "motorization", "execution"] {
            assert!(war.get(k).is_none(), "{k}");
        }
        // the plan itself is not changed
        assert_eq!(plan["war"]["enemies"], json!(["POL"]));
    }
}
