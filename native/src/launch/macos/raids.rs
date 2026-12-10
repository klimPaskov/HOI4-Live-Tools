//! Raids (seat T, 10 Dec 2026; Götterdämmerung): one read and one act tool over the game's own raid commands.
//!
//! `hoi4_raids` (read, no input): the raid types and categories of the running game's files (common/raids, every
//! file, so a mod's own raids appear without a code change) and the player's OWN raid instances as the in-process
//! module reads them (op `raids`, core/raids.c: the game's own per-country raid record; id, type key, phase, risk,
//! auto-launch, auto-complete). Nothing of another country's raids is read.
//!
//! `hoi4_raid` (act): one own raid instance's buttons, each the command the raid panel posts, through the module's
//! `raids` family after its own checks (a live object of NRaids::CRaidInstance through the game's resolver, owned by
//! the player) and the game's own "can do":
//! * `launch`   CExecuteRaidCommand (raids.execute)        the game: not in progress, the instance's launch check;
//! * `cancel`   CCancelRaidCommand (raids.cancel);
//! * `risk`     CSetRaidRiskLevelCommand (raids.risk)       LOW / MEDIUM / HIGH, the game: phase before IN_PROGRESS;
//! * `auto_launch` CSetRaidAutoLaunchOption (raids.auto_launch) VERY_LOW .. VERY_HIGH (the panel's success threshold);
//! * `auto_complete` CSetRaidAutoComplete (raids.auto_complete) true / false.
//!
//! Validation before any post, each a typed refusal with its remedy: raid_unknown (not one of ours, with the ids we
//! have), raid_not_prepared (launch before PREPARED), raid_in_progress (a setting during or after the raid),
//! raid_ended, nothing_to_change. Journalled (intent before the post); the read-back is the module's raids read: the
//! phase IN_PROGRESS/ENDED after a launch, the raid ENDED or gone after a cancel, the setting equal after a change.
//! There is no mouse path: without the family (HOI4_BACKEND=inprocess with raids opted in, until S23-RAID passes)
//! the act is refused not_yet_built, nothing sent. Raid CREATION is not built yet (CCreateRaidCommand needs the target
//! and source structures; the raid panel's Create stays the way until then).
use super::inproc::{self, Channel};
use crate::error::{Error, Result};
use crate::script::{self, Block, Entry, Val};
use serde_json::{json, Map, Value};
use std::path::Path;

pub(super) const TOOL: &str = "hoi4_raids";
pub(super) const ACT: &str = "hoi4_raid";

/// The engine's own spellings (its raid save writer writes these; index = the stored value).
pub(super) const RISKS: [&str; 3] = ["LOW", "MEDIUM", "HIGH"];
pub(super) const AUTO_LAUNCH: [&str; 5] = ["VERY_LOW", "LOW", "MEDIUM", "HIGH", "VERY_HIGH"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct RaidType {
    pub key: String,
    pub category: String,
    pub days_to_prepare: Option<f64>,
    pub command_power: Option<f64>,
    pub targets: Vec<String>,
    pub units: Value,
    pub essential_equipment: Vec<(String, f64)>,
    pub dlc: Vec<String>,
    pub launch_requires: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Category {
    pub key: String,
    pub intel_source: Option<String>,
    pub free_targeting: bool,
    pub dlc: Vec<String>,
    pub available: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Catalog {
    pub types: Vec<RaidType>,
    pub categories: Vec<Category>,
}

/// An own raid instance as the module reads it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Instance {
    pub id: u64,
    pub kind: String,
    pub phase: String,
    pub risk: String,
    pub auto_launch: String,
    pub auto_complete: bool,
}

fn text(e: &Entry) -> String {
    match &e.val {
        Val::Scalar(v) => format!("{} = {}", e.key, v.trim_matches('"')),
        Val::Block(inner) => {
            let body: Vec<String> = inner.iter().map(text).collect();
            let full = format!("{} = {{ {} }}", e.key, body.join(" "));
            if full.chars().count() > 200 {
                format!("{}...", full.chars().take(197).collect::<String>())
            } else {
                full
            }
        }
    }
}

fn dlcs(b: &[Entry]) -> Vec<String> {
    let mut out = Vec::new();
    for e in b {
        match &e.val {
            Val::Scalar(v) if e.key == "has_dlc" => out.push(v.trim_matches('"').to_string()),
            Val::Block(inner) => out.extend(dlcs(inner)),
            Val::Scalar(_) => {}
        }
    }
    out.sort();
    out.dedup();
    out
}

fn block_value(b: &[Entry]) -> Value {
    let mut m = Map::new();
    for e in b {
        let v = match &e.val {
            Val::Scalar(s) => s
                .parse::<f64>()
                .map(|n| json!(n))
                .unwrap_or_else(|_| json!(s.trim_matches('"'))),
            Val::Block(inner) if inner.iter().all(|i| i.key.is_empty()) => {
                json!(inner
                    .iter()
                    .filter_map(|i| i.val.scalar())
                    .collect::<Vec<_>>())
            }
            Val::Block(inner) => block_value(inner),
        };
        m.insert(e.key.clone(), v);
    }
    Value::Object(m)
}

pub(super) fn parse(entries: &[Entry]) -> Catalog {
    let mut c = Catalog::default();
    for top in entries.all("types") {
        for e in top.block() {
            let b = e.val.block();
            if b.is_empty() || e.key.is_empty() {
                continue;
            }
            let launch = b.find_val("launchable").map(Val::block).unwrap_or(&[]);
            c.types.push(RaidType {
                key: e.key.clone(),
                category: b.text("category").unwrap_or_default().to_string(),
                days_to_prepare: b.number("days_to_prepare"),
                command_power: b.number("command_power"),
                targets: b
                    .find_val("target_type")
                    .map(Val::block)
                    .unwrap_or(&[])
                    .iter()
                    .map(|t| t.key.clone())
                    .collect(),
                units: block_value(
                    b.find_val("unit_requirements")
                        .map(Val::block)
                        .unwrap_or(&[]),
                ),
                essential_equipment: b
                    .find_val("essential_equipment")
                    .map(Val::block)
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|q| Some((q.key.clone(), q.val.scalar()?.parse().ok()?)))
                    .collect(),
                dlc: dlcs(b.find_val("allowed").map(Val::block).unwrap_or(&[])),
                launch_requires: launch.iter().map(text).collect(),
            });
        }
    }
    for top in entries.all("categories") {
        for e in top.block() {
            let b = e.val.block();
            if e.key.is_empty() {
                continue;
            }
            c.categories.push(Category {
                key: e.key.clone(),
                intel_source: b.text("intel_source").map(str::to_string),
                free_targeting: b.text("free_targeting") == Some("yes"),
                dlc: dlcs(b.find_val("visible").map(Val::block).unwrap_or(&[])),
                available: b
                    .find_val("available")
                    .map(Val::block)
                    .unwrap_or(&[])
                    .iter()
                    .map(text)
                    .collect(),
            });
        }
    }
    c
}

fn load(dir: &Path) -> Catalog {
    parse(&script::parse_dir(&dir.join("common/raids")))
}

/// The module's raids read as instances; a reply without the rows is the module's refusal.
pub(super) fn instances(reply: &Value) -> Result<Vec<Instance>> {
    let Some(rows) = reply["raids"].as_array() else {
        let why = reply["reason"]
            .as_str()
            .or_else(|| reply["error"].as_str())
            .unwrap_or("no raids rows in the module's reply");
        return Err(Error::new(
            "in_process_unavailable",
            format!("the raids read: {why}"),
        ));
    };
    rows.iter()
        .map(|r| {
            let id = r["id"]
                .as_str()
                .and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok())
                .filter(|v| *v != 0);
            let s = |k: &str| r[k].as_str().map(str::to_string);
            match (
                id,
                s("type"),
                s("phase"),
                s("risk"),
                s("auto_launch"),
                r["auto_complete"].as_bool(),
            ) {
                (
                    Some(id),
                    Some(kind),
                    Some(phase),
                    Some(risk),
                    Some(auto_launch),
                    Some(auto_complete),
                ) => Ok(Instance {
                    id,
                    kind,
                    phase,
                    risk,
                    auto_launch,
                    auto_complete,
                }),
                _ => Err(Error::new(
                    "in_process_unavailable",
                    format!("a raids row the runtime does not read: {r}"),
                )),
            }
        })
        .collect()
}

fn read_channel() -> Option<Channel> {
    if inproc::os_unavailable().is_some() {
        return None;
    }
    let ch = Channel::connect()?;
    // optional, not a required hello field: a module without raid facts still serves every other tool
    (ch.hello.get("raids_read").and_then(Value::as_bool) == Some(true)).then_some(ch)
}

fn own_raids(ch: &mut Channel) -> Result<Vec<Instance>> {
    instances(&ch.call_raw(json!({"op":"raids"}))?)
}

fn instance_json(i: &Instance) -> Value {
    json!({"id": format!("0x{:x}", i.id), "type": i.kind, "phase": i.phase, "risk": i.risk,
           "auto_launch": i.auto_launch, "auto_complete": i.auto_complete})
}

pub(super) fn answer(cat: &Catalog, own: std::result::Result<Vec<Instance>, String>) -> Value {
    let types: Vec<Value> = cat
        .types
        .iter()
        .map(|t| {
            json!({"type": t.key, "category": t.category, "days_to_prepare": t.days_to_prepare,
                   "command_power": t.command_power, "targets": t.targets, "unit_requirements": t.units,
                   "essential_equipment": t.essential_equipment.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<_, _>>(),
                   "dlc": t.dlc, "launch_requires": t.launch_requires})
        })
        .collect();
    let cats: Vec<Value> = cat
        .categories
        .iter()
        .map(|c| json!({"category": c.key, "intel_source": c.intel_source, "free_targeting": c.free_targeting, "dlc": c.dlc, "available": c.available}))
        .collect();
    let (rows, why) = match own {
        Ok(v) => (
            Value::Array(v.iter().map(instance_json).collect()),
            Value::Null,
        ),
        Err(e) => (Value::Null, json!(e)),
    };
    json!({"own_raids": rows, "own_raids_unavailable": why, "types": types, "categories": cats,
           "settings": {"risk": RISKS, "auto_launch": AUTO_LAUNCH},
           "create": "not built: create a raid with the raid panel's Create; then hoi4_raid launches, cancels and sets it"})
}

pub(super) fn call(
    process: &dyn crate::platform::Process,
    args: &Map<String, Value>,
) -> Result<Value> {
    super::allowed(args, &[])?;
    let dir = super::mgmt::game_dir(process)?;
    let cat = script::cached(&dir, "raids", load);
    let mut prio = None;
    let own = match read_channel() {
        Some(mut ch) => ch
            .call_raw(json!({"op":"raids"}))
            .and_then(|r| {
                prio = priority(&r);
                instances(&r)
            })
            .map_err(|e| e.message),
        None => Err(
            "the in-process module is not loaded or its raid facts did not resolve on this build"
                .to_string(),
        ),
    };
    let mut out = answer(&cat, own);
    out["priority"] = json!(prio);
    Ok(out)
}

/// What one act call asks, checked against the own raids before anything is sent (pure).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ask {
    pub raid: u64,
    pub action: &'static str,
    pub op: &'static str,
    pub val: Option<i64>,
}

fn parse_id(s: &str) -> Option<u64> {
    u64::from_str_radix(s.trim().trim_start_matches("0x"), 16)
        .ok()
        .filter(|v| *v != 0)
}

/// The country's raid priority (0..2) as the module reads it (None: not proven on this build).
pub(super) fn priority(reply: &Value) -> Option<i64> {
    reply["priority"].as_i64().filter(|p| (0..3).contains(p))
}

/// `priority`: the country-wide raid priority (no raid named): the panel's priority, 0..2, the game's own range.
pub(super) fn ask_priority(args: &Map<String, Value>, now: Option<i64>) -> Result<Ask> {
    let v = args
        .get("value")
        .and_then(Value::as_i64)
        .filter(|v| (0..3).contains(v))
        .ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "value: the raid priority 0, 1 or 2 (the game refuses 3 and above)",
            )
        })?;
    if now.is_none() {
        return Err(Error::new("in_process_unavailable", "the raid priority is not read on this build, so it could not be verified; nothing was sent"));
    }
    if now == Some(v) {
        return Err(Error::new(
            "nothing_to_change",
            format!("the raid priority is already {v}; nothing was sent"),
        ));
    }
    Ok(Ask {
        raid: 0,
        action: "priority",
        op: "typed.raid_priority",
        val: Some(v),
    })
}

pub(super) fn ask(args: &Map<String, Value>, own: &[Instance]) -> Result<Ask> {
    let raid = args
        .get("raid")
        .and_then(Value::as_str)
        .and_then(parse_id)
        .ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "raid: the id of one of our raids (hoi4_raids own_raids[].id)",
            )
        })?;
    let Some(inst) = own.iter().find(|i| i.id == raid) else {
        let ids: Vec<String> = own
            .iter()
            .map(|i| format!("0x{:x} {} {}", i.id, i.kind, i.phase))
            .collect();
        return Err(Error::new(
            "raid_unknown",
            format!(
                "0x{raid:x} is none of our raids ({}); read hoi4_raids again; nothing was sent",
                if ids.is_empty() {
                    "we have none".to_string()
                } else {
                    ids.join(", ")
                }
            ),
        ));
    };
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let value = args.get("value");
    let pick = |names: &[&str]| -> Result<i64> {
        let v = value
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_uppercase();
        names
            .iter()
            .position(|n| *n == v)
            .map(|p| p as i64)
            .ok_or_else(|| {
                Error::new(
                    "invalid_arguments",
                    format!("value: one of {}", names.join(", ")),
                )
            })
    };
    let ended = inst.phase == "ENDED";
    let running = inst.phase == "IN_PROGRESS";
    if ended {
        return Err(Error::new(
            "raid_ended",
            "this raid has ended; nothing to do with it; nothing was sent",
        ));
    }
    let done = |what: &str| {
        Error::new(
            "nothing_to_change",
            format!("the raid already has {what}; nothing was sent"),
        )
    };
    let a = match action {
        "launch" => {
            if running {
                return Err(done("launched (IN_PROGRESS)"));
            }
            if inst.phase != "PREPARED" {
                return Err(Error::new(
                    "raid_not_prepared",
                    format!("the raid is {} (launch needs PREPARED): wait for its preparation, or set auto_launch so the game launches it; nothing was sent", inst.phase),
                ));
            }
            Ask { raid, action: "launch", op: "raids.execute", val: None }
        }
        "cancel" => Ask { raid, action: "cancel", op: "raids.cancel", val: None },
        "risk" | "auto_launch" | "auto_complete" if running => {
            return Err(Error::new(
                "raid_in_progress",
                "the raid is under way: its settings no longer change (the game refuses); nothing was sent",
            ))
        }
        "risk" => {
            let v = pick(&RISKS)?;
            if RISKS[v as usize] == inst.risk {
                return Err(done(&format!("risk {}", inst.risk)));
            }
            Ask { raid, action: "risk", op: "raids.risk", val: Some(v) }
        }
        "auto_launch" => {
            let v = pick(&AUTO_LAUNCH)?;
            if AUTO_LAUNCH[v as usize] == inst.auto_launch {
                return Err(done(&format!("auto_launch {}", inst.auto_launch)));
            }
            Ask { raid, action: "auto_launch", op: "raids.auto_launch", val: Some(v) }
        }
        "auto_complete" => {
            let v = value.and_then(Value::as_bool).ok_or_else(|| {
                Error::new("invalid_arguments", "value: true or false for auto_complete")
            })?;
            if v == inst.auto_complete {
                return Err(done(&format!("auto_complete {v}")));
            }
            Ask { raid, action: "auto_complete", op: "raids.auto_complete", val: Some(i64::from(v)) }
        }
        _ => {
            return Err(Error::new(
                "invalid_arguments",
                "action: launch, cancel, risk, auto_launch or auto_complete",
            ))
        }
    };
    Ok(a)
}

/// The read-back: what the own raids show after the post.
pub(super) fn settled(a: &Ask, own: &[Instance]) -> super::journal::Outcome {
    use super::journal::Outcome;
    let Some(i) = own.iter().find(|i| i.id == a.raid) else {
        return if a.action == "cancel" {
            Outcome::Reached(json!({"raid": format!("0x{:x}", a.raid), "gone": true}))
        } else {
            Outcome::TargetAbsent(json!({"raid": format!("0x{:x}", a.raid), "gone": true}))
        };
    };
    let row = instance_json(i);
    let reached = match a.action {
        "launch" => i.phase == "IN_PROGRESS" || i.phase == "ENDED",
        "cancel" => i.phase == "ENDED",
        "risk" => a.val.is_some_and(|v| RISKS[v as usize] == i.risk),
        "auto_launch" => a
            .val
            .is_some_and(|v| AUTO_LAUNCH[v as usize] == i.auto_launch),
        "auto_complete" => a.val.is_some_and(|v| (v == 1) == i.auto_complete),
        _ => false,
    };
    if reached {
        Outcome::Reached(row)
    } else {
        Outcome::Unknown
    }
}

pub(super) fn act(
    args: &Map<String, Value>,
    process: &(dyn crate::platform::Process + Send + Sync),
    guard: &mut super::Guard,
    authority: &super::InputAuthority,
    actions: &mut super::journal::GameJournal,
) -> Result<Value> {
    super::allowed(
        args,
        &["raid", "action", "value", "request_id", "lease_token"],
    )?;
    let mut rd = read_channel().ok_or_else(|| {
        Error::new(
            "not_yet_built",
            "hoi4_raid needs the in-process module with its raid facts resolved (its read names our raids); there is no mouse path; nothing was sent",
        )
    })?;
    let first = rd.call_raw(json!({"op":"raids"}))?;
    let own = instances(&first)?;
    let is_priority = args.get("action").and_then(Value::as_str) == Some("priority");
    let a = if is_priority {
        ask_priority(args, priority(&first))?
    } else {
        ask(args, &own)?
    };
    let family = if is_priority { "typed" } else { "raids" };
    let Some(mut ch) = inproc::route(family) else {
        return Err(Error::new(
            "not_yet_built",
            "hoi4_raid posts only through the in-process module's raids family (HOI4_BACKEND=inprocess with raids opted in, until S23-RAID passes); there is no mouse path; nothing was sent",
        ));
    };
    let vals: Vec<i64> = a.val.into_iter().collect();
    let req = super::inproc_units::request(a.op, &[a.raid], &[], &vals, None)?;
    let check = if is_priority {
        "this raid priority now (the game's own check)"
    } else {
        "this raid order now (the raid panel's own check)"
    };
    let id = super::string(args, "request_id")?;
    let token = super::string(args, "lease_token")?;
    let epoch = guard.observe(process)?.epoch;
    authority.authorize(token, &epoch)?;
    let what = json!({"kind":"raid","raid":(a.raid != 0).then(|| format!("0x{:x}", a.raid)),"action":a.action,"value":args.get("value")});
    let mut reply = Value::Null;
    let refused = std::cell::Cell::new(false);
    let ask = a.clone();
    let mut settle = || -> Result<super::journal::Outcome> {
        if refused.get() {
            return Ok(super::journal::Outcome::Unchanged(
                json!({"refused_by_game_check": true}),
            ));
        }
        let mut c = read_channel()
            .ok_or_else(|| Error::new("in_process_unavailable", "the raids read is gone"))?;
        if ask.action == "priority" {
            let r = c.call_raw(json!({"op":"raids"}))?;
            let now = priority(&r);
            return Ok(if now == ask.val {
                super::journal::Outcome::Reached(json!({"priority": now}))
            } else {
                super::journal::Outcome::Unknown
            });
        }
        Ok(settled(&ask, &own_raids(&mut c)?))
    };
    let mut dispatch = || {
        authority.authorize(token, &epoch)?;
        let body = ch.post_raw(req.clone())?;
        match super::inproc_units::routed(body, check) {
            inproc::Routed::Done(body) => {
                reply = body;
                Ok(())
            }
            inproc::Routed::Refused(what) => {
                refused.set(true);
                Err(inproc::refused_error(&what))
            }
            inproc::Routed::Gui => Err(Error::new(
                "in_process_unavailable",
                "the module did not post it (see its log); there is no mouse path for a raid order, so nothing was sent",
            )),
        }
    };
    let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
    Ok(json!({"receipt": receipt, "in_process": reply}))
}

pub(super) fn tools() -> Vec<Value> {
    vec![
        json!({"name": TOOL, "description": "Read-only, no input: raids (Götterdämmerung). The raid types and categories of the running game's files (common/raids, mods included): per type its category, days to prepare, command power, target kinds, unit requirements, essential equipment, DLC and launch conditions; per category its intel source, free targeting, DLC and availability. And our country's raid priority (priority, 0..2, null when not read on this build) and our OWN raids as the in-process module reads them (own_raids: id, type, phase NONE/ASSEMBLING/PREPARING/PREPARED/IN_PROGRESS/ENDED, risk LOW/MEDIUM/HIGH, auto_launch VERY_LOW..VERY_HIGH, auto_complete); own_raids_unavailable says why when the module is not loaded. No other country's raids are read. Use the ids with hoi4_raid. Raid creation is not built yet (the raid panel's Create).", "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}}),
        json!({"name": ACT, "description": "One of OUR raids (id from hoi4_raids): action launch (needs PREPARED), cancel, risk (value LOW/MEDIUM/HIGH), auto_launch (value VERY_LOW..VERY_HIGH: the success level at which the game launches it) or auto_complete (value true/false). action priority (no raid): our country's raid priority, value 0..2 (the panel's priority; the game's own range), posted through the typed family and verified from the module's raid read (priority). Each is the raid panel's own command through the in-process module's raids family (HOI4_BACKEND=inprocess with raids opted in until S23-RAID passes; no mouse path, otherwise not_yet_built, nothing sent). Typed refusals before any post: raid_unknown (lists our raids), raid_not_prepared, raid_in_progress, raid_ended, nothing_to_change, invalid_arguments; the game's own check decides the rest (refused_by_game_check). Journalled; verified from the module's raid read (launch: IN_PROGRESS or ENDED; cancel: ENDED or gone; a setting: the new value).", "inputSchema": {"type": "object", "properties": {"raid": {"type": "string", "pattern": "^(0x)?[0-9a-fA-F]+$"}, "action": {"type": "string", "enum": ["launch", "cancel", "risk", "auto_launch", "auto_complete", "priority"]}, "value": {"type": ["string", "boolean", "integer"]}, "request_id": {"type": "string"}, "lease_token": {"type": "string"}}, "required": ["action", "request_id", "lease_token"], "additionalProperties": false}}),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: &str = "types = {
      facility_strike = { days_to_prepare = 90 category = air_raids command_power = 25 allowed = { has_dlc = \"Gotterdammerung\" }
        launchable = { has_war_with = FROM } target_type = { building = { tags = facility } }
        unit_requirements = { equipment = { type = { tactical_bomber } amount = { min = 70 } } } }
      airborne_assault = { days_to_prepare = 30 category = paratrooper_raids unit_requirements = { battalion_types = { paratrooper = { min = 3 } } }
        essential_equipment = { transport_plane_equipment = 10 } target_type = { state = { } } }
    }
    categories = { nuclear_raids = { intel_source = air free_targeting = yes available = { OR = { has_country_flag = early_nuclear_raid_unlock } } } }";

    fn inst(phase: &str) -> Instance {
        Instance {
            id: 0x6000_1000,
            kind: "facility_strike".into(),
            phase: phase.into(),
            risk: "MEDIUM".into(),
            auto_launch: "HIGH".into(),
            auto_complete: false,
        }
    }
    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn the_catalog_is_read_from_the_files_with_mods_alike() {
        let c = parse(&script::parse(FILES));
        assert_eq!(c.types.len(), 2);
        let t = &c.types[0];
        assert_eq!(
            (
                t.key.as_str(),
                t.category.as_str(),
                t.days_to_prepare,
                t.command_power
            ),
            ("facility_strike", "air_raids", Some(90.0), Some(25.0))
        );
        assert_eq!(t.targets, vec!["building".to_string()]);
        assert_eq!(t.dlc, vec!["Gotterdammerung".to_string()]);
        assert_eq!(t.launch_requires, vec!["has_war_with = FROM".to_string()]);
        assert_eq!(t.units["equipment"]["amount"]["min"], 70.0);
        assert_eq!(
            c.types[1].essential_equipment,
            vec![("transport_plane_equipment".to_string(), 10.0)]
        );
        assert!(
            c.categories[0].free_targeting
                && c.categories[0].intel_source.as_deref() == Some("air")
        );
    }

    #[test]
    fn the_module_rows_are_read_and_a_refusal_says_why() {
        let r = json!({"ok":true,"raids":[{"id":"0x60001000","type":"facility_strike","phase":"PREPARED","risk":"LOW","auto_launch":"HIGH","auto_complete":true}],"n":1});
        let v = instances(&r).unwrap();
        assert_eq!(v[0].id, 0x6000_1000);
        assert!(v[0].auto_complete);
        let e = instances(&json!({"ok":false,"reason":"raid facts unresolved on this build"}))
            .unwrap_err();
        assert!(e.message.contains("unresolved"));
        assert!(instances(&json!({"raids":[{"id":"0x0"}]})).is_err());
    }

    #[test]
    fn every_action_is_validated_before_anything_is_sent() {
        let own = vec![inst("PREPARED")];
        let ok = ask(&args(json!({"raid":"0x60001000","action":"launch"})), &own).unwrap();
        assert_eq!((ok.op, ok.val), ("raids.execute", None));
        let r = ask(
            &args(json!({"raid":"60001000","action":"risk","value":"high"})),
            &own,
        )
        .unwrap();
        assert_eq!((r.op, r.val), ("raids.risk", Some(2)));
        let al = ask(
            &args(json!({"raid":"0x60001000","action":"auto_launch","value":"VERY_LOW"})),
            &own,
        )
        .unwrap();
        assert_eq!(al.val, Some(0));
        let ac = ask(
            &args(json!({"raid":"0x60001000","action":"auto_complete","value":true})),
            &own,
        )
        .unwrap();
        assert_eq!((ac.op, ac.val), ("raids.auto_complete", Some(1)));
        let code = |v: Value, own: &[Instance]| ask(&args(v), own).unwrap_err().code;
        assert_eq!(
            code(json!({"raid":"0x1","action":"launch"}), &own),
            "raid_unknown"
        );
        assert_eq!(
            code(
                json!({"raid":"0x60001000","action":"launch"}),
                &[inst("PREPARING")]
            ),
            "raid_not_prepared"
        );
        assert_eq!(
            code(
                json!({"raid":"0x60001000","action":"risk","value":"LOW"}),
                &[inst("IN_PROGRESS")]
            ),
            "raid_in_progress"
        );
        assert_eq!(
            code(
                json!({"raid":"0x60001000","action":"cancel"}),
                &[inst("ENDED")]
            ),
            "raid_ended"
        );
        assert_eq!(
            code(
                json!({"raid":"0x60001000","action":"risk","value":"MEDIUM"}),
                &own
            ),
            "nothing_to_change"
        );
        assert_eq!(
            code(
                json!({"raid":"0x60001000","action":"risk","value":"EXTREME"}),
                &own
            ),
            "invalid_arguments"
        );
        assert_eq!(
            code(
                json!({"raid":"0x60001000","action":"auto_complete","value":"yes"}),
                &own
            ),
            "invalid_arguments"
        );
        assert_eq!(
            code(json!({"raid":"0x60001000","action":"explode"}), &own),
            "invalid_arguments"
        );
        assert_eq!(code(json!({"action":"launch"}), &own), "invalid_arguments");
    }

    #[test]
    fn the_raid_priority_is_validated_and_read() {
        assert_eq!(priority(&json!({"raids":[],"priority":2})), Some(2));
        assert_eq!(priority(&json!({"raids":[],"priority":5})), None);
        let a = ask_priority(&args(json!({"action":"priority","value":1})), Some(0)).unwrap();
        assert_eq!((a.op, a.val, a.raid), ("typed.raid_priority", Some(1), 0));
        assert_eq!(
            ask_priority(&args(json!({"action":"priority","value":1})), Some(1))
                .unwrap_err()
                .code,
            "nothing_to_change"
        );
        assert_eq!(
            ask_priority(&args(json!({"action":"priority","value":3})), Some(1))
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
        assert_eq!(
            ask_priority(&args(json!({"action":"priority","value":1})), None)
                .unwrap_err()
                .code,
            "in_process_unavailable"
        );
    }

    #[test]
    fn the_read_back_proves_each_action() {
        use super::super::journal::Outcome;
        let a = ask(
            &args(json!({"raid":"0x60001000","action":"launch"})),
            &[inst("PREPARED")],
        )
        .unwrap();
        assert!(matches!(
            settled(&a, &[inst("IN_PROGRESS")]),
            Outcome::Reached(_)
        ));
        assert!(matches!(settled(&a, &[inst("PREPARED")]), Outcome::Unknown));
        assert!(matches!(settled(&a, &[]), Outcome::TargetAbsent(_)));
        let c = ask(
            &args(json!({"raid":"0x60001000","action":"cancel"})),
            &[inst("PREPARING")],
        )
        .unwrap();
        assert!(matches!(settled(&c, &[]), Outcome::Reached(_)));
        let r = ask(
            &args(json!({"raid":"0x60001000","action":"risk","value":"HIGH"})),
            &[inst("PREPARING")],
        )
        .unwrap();
        let mut after = inst("PREPARING");
        after.risk = "HIGH".into();
        assert!(matches!(settled(&r, &[after]), Outcome::Reached(_)));
        assert!(matches!(
            settled(&r, &[inst("PREPARING")]),
            Outcome::Unknown
        ));
    }

    #[test]
    fn the_answer_says_why_own_raids_are_missing() {
        let c = parse(&script::parse(FILES));
        let a = answer(&c, Err("no module".into()));
        assert!(a["own_raids"].is_null() && a["own_raids_unavailable"] == "no module");
        let a = answer(&c, Ok(vec![inst("PREPARED")]));
        assert_eq!(a["own_raids"][0]["id"], "0x60001000");
        assert_eq!(
            a["types"][1]["essential_equipment"]["transport_plane_equipment"],
            10.0
        );
    }
}
