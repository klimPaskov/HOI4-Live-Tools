//! Seat T (10 Dec): the base game's per-object settings that had no tool, one read and one act tool over the module's
//! `typed` family. Each setting is the game's own command (the same one its button posts), validated before anything is
//! sent, journalled, and verified from the game itself:
//!
//! * `cohesion`: a battle plan's cohesion on one of our armies or army groups (CSetOrderGroupCohesionTypeCommand). The
//!   choices are the entries of the running game's `NMilitary.PLAN_COHESION_WEIGHTS` (mods alike; the last one never
//!   moves units). Read back: the group's cohesion field that the command's own execution stores (module `typed_read`).
//! * `line_convert`: a production line's "convert existing equipment" toggle (CSetProductionLineConvertCommand). Read
//!   back the same way, from the line.
//! * `ground_crews`: the air panel's "More Ground Crews" in one strategic air region, bought or cancelled
//!   (CMoreGroundCrewsCommand: command power, AIR_MORE_GROUND_CREWS_COST, for an efficiency boost there). Read back by
//!   the game's own "has this country More Ground Crews in this region" lookup that the command's check calls (module
//!   `typed_crews`).
//!
//! Only our own objects are read: the module checks each object with the game's resolver and owner getter.
use super::inproc::{self, Channel};
use crate::error::{Error, Result};
use serde_json::{json, Map, Value};

pub(super) const TOOL: &str = "hoi4_settings";
pub(super) const ACT: &str = "hoi4_setting";
const SETTINGS: [&str; 3] = ["cohesion", "line_convert", "ground_crews"];

/// The cohesion choices of the running game: the number of `PLAN_COHESION_WEIGHTS` entries (later files win).
pub(super) fn cohesion_count(texts: &[String]) -> Option<usize> {
    let mut n = None;
    for t in texts {
        let mut rest = t.as_str();
        while let Some(at) = rest.find("PLAN_COHESION_WEIGHTS") {
            rest = &rest[at + "PLAN_COHESION_WEIGHTS".len()..];
            let Some(body) = rest
                .trim_start()
                .strip_prefix('=')
                .map(str::trim_start)
                .and_then(|s| s.strip_prefix('{'))
            else {
                continue;
            };
            let Some(end) = body.find('}') else { break };
            let k = body[..end]
                .split(',')
                .filter(|s| s.trim().parse::<f64>().is_ok())
                .count();
            if k > 0 {
                n = Some(k);
            }
        }
    }
    n
}

fn hex(v: u64) -> String {
    format!("0x{v:x}")
}
fn parse_hex(s: &str) -> Option<u64> {
    u64::from_str_radix(s.trim().trim_start_matches("0x"), 16)
        .ok()
        .filter(|v| *v != 0)
}

/// Our groups and lines as the reads give them (address, name), and the game's cohesion count.
#[derive(Clone, Debug, Default)]
pub(super) struct Ctx {
    pub groups: Vec<(u64, String)>,
    pub lines: Vec<(u64, String)>,
    pub cohesion: Option<usize>,
}

/// What one act call asks, checked before anything is sent (pure).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ask {
    pub setting: &'static str,
    pub op: &'static str,
    pub obj: u64,
    pub vals: Vec<i64>,
    /// the value the read-back must show
    pub want: i64,
    pub region: Option<i32>,
}

fn pick(list: &[(u64, String)], target: &str, what: &str) -> Result<u64> {
    if let Some(a) = parse_hex(target).filter(|a| list.iter().any(|(x, _)| x == a)) {
        return Ok(a);
    }
    let hits: Vec<u64> = list
        .iter()
        .filter(|(_, n)| n.eq_ignore_ascii_case(target.trim()))
        .map(|(a, _)| *a)
        .collect();
    match hits.len() {
        1 => Ok(hits[0]),
        0 => Err(Error::new(
            "target_unknown",
            format!("{target:?} is none of our {what} ({}); nothing was sent",
                if list.is_empty() { "we have none".to_string() } else {
                    list.iter().take(12).map(|(a, n)| format!("{n} {}", hex(*a))).collect::<Vec<_>>().join(", ")
                }),
        )),
        _ => Err(Error::new("target_ambiguous", format!("several of our {what} are named {target:?}: name one by its address; nothing was sent"))),
    }
}

/// `current`: the value the game shows now for the target (None = not read), so a no-op is refused before posting.
pub(super) fn ask(
    args: &Map<String, Value>,
    ctx: &Ctx,
    current: &dyn Fn(&Ask) -> Option<i64>,
) -> Result<Ask> {
    let setting = args
        .get("setting")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let target = args
        .get("target")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            args.get("target")
                .and_then(Value::as_i64)
                .map(|v| v.to_string())
        })
        .ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "target: the group / line (name or address) or the strategic region id",
            )
        })?;
    let value = args.get("value");
    let a = match setting {
        "cohesion" => {
            let n = ctx.cohesion.ok_or_else(|| {
                Error::new(
                    "definition_unavailable",
                    "the game's PLAN_COHESION_WEIGHTS define was not read; nothing was sent",
                )
            })?;
            let v = value.and_then(Value::as_i64).filter(|v| *v >= 0 && (*v as usize) < n).ok_or_else(|| {
                Error::new("invalid_arguments", format!("value: a cohesion index 0..{} (the entries of PLAN_COHESION_WEIGHTS; {} never moves units)", n - 1, n - 1))
            })?;
            let obj = pick(&ctx.groups, &target, "armies or army groups")?;
            Ask {
                setting: "cohesion",
                op: "typed.cohesion",
                obj,
                vals: vec![v],
                want: v,
                region: None,
            }
        }
        "line_convert" => {
            let v = value.and_then(Value::as_bool).ok_or_else(|| {
                Error::new(
                    "invalid_arguments",
                    "value: true or false (convert existing equipment)",
                )
            })?;
            let obj = pick(&ctx.lines, &target, "production lines")?;
            Ask {
                setting: "line_convert",
                op: "typed.line_convert",
                obj,
                vals: vec![i64::from(v)],
                want: i64::from(v),
                region: None,
            }
        }
        "ground_crews" => {
            let v = value.and_then(Value::as_bool).ok_or_else(|| {
                Error::new(
                    "invalid_arguments",
                    "value: true to buy More Ground Crews in the region, false to cancel them",
                )
            })?;
            let st = target
                .trim()
                .parse::<i32>()
                .ok()
                .filter(|s| *s > 0)
                .ok_or_else(|| {
                    Error::new("invalid_arguments", "target: a strategic (air) region id")
                })?;
            Ask {
                setting: "ground_crews",
                op: "typed.ground_crews",
                obj: 0,
                vals: vec![i64::from(st), i64::from(v)],
                want: i64::from(v),
                region: Some(st),
            }
        }
        _ => {
            return Err(Error::new(
                "invalid_arguments",
                format!("setting: one of {}", SETTINGS.join(", ")),
            ))
        }
    };
    if current(&a) == Some(a.want) {
        return Err(Error::new(
            "nothing_to_change",
            format!("{} already shows {}; nothing was sent", a.setting, a.want),
        ));
    }
    Ok(a)
}

/// The read-back after the post: the game's own value against the asked one.
pub(super) fn settled(a: &Ask, now: Option<i64>) -> super::journal::Outcome {
    use super::journal::Outcome;
    let row = json!({"setting": a.setting, "target": a.region.map_or_else(|| json!(hex(a.obj)), |s| json!(s)), "read": now});
    match now {
        Some(v) if v == a.want => Outcome::Reached(row),
        Some(_) => Outcome::Unknown,
        None => Outcome::TargetAbsent(row),
    }
}

fn channel() -> Option<Channel> {
    if inproc::os_unavailable().is_some() {
        return None;
    }
    let ch = Channel::connect()?;
    ch.hello
        .get("typed_reads")
        .is_some_and(Value::is_object)
        .then_some(ch)
}

/// The module's read of the asked value (None: not one of ours, or no read on this build).
fn read_now(ch: &mut Channel, a: &Ask) -> Result<Option<i64>> {
    let reply = match a.region {
        Some(s) => ch.call_raw(json!({"op":"typed_crews","regions":s.to_string()}))?,
        None => ch.call_raw(json!({"op":"typed_read","cmd":a.op,"objs":hex(a.obj)}))?,
    };
    if let Some(why) = reply["reason"].as_str() {
        return Err(Error::new(
            "in_process_unavailable",
            format!("the {} read: {why}", a.setting),
        ));
    }
    Ok(match a.region {
        Some(_) => reply["crews"][0]["ground_crews"].as_bool().map(i64::from),
        None => reply["values"][0].as_i64(),
    })
}

fn context(process: &dyn crate::platform::Process) -> Ctx {
    let mut c = Ctx::default();
    if let Some(snap) = super::inproc_armies::prefetch(None) {
        c.groups = snap
            .groups
            .values()
            .filter_map(|g| {
                Some((
                    parse_hex(g["addr"].as_str()?)?,
                    g["name"].as_str().unwrap_or_default().to_string(),
                ))
            })
            .collect();
    }
    if let Ok(lines) = super::production::lines(process) {
        c.lines = lines
            .iter()
            .filter(|l| l.address != 0)
            .map(|l| (l.address, l.key.clone().unwrap_or_default()))
            .collect();
    }
    if let Ok(dir) = super::mgmt::game_dir(process) {
        c.cohesion = cohesion_count(&super::volunteers::define_texts(&dir));
    }
    c
}

pub(super) fn call(
    process: &dyn crate::platform::Process,
    args: &Map<String, Value>,
) -> Result<Value> {
    super::allowed(args, &["regions"])?;
    let ctx = context(process);
    let regions: Vec<i32> = args
        .get("regions")
        .and_then(Value::as_array)
        .map(|v| {
            v.iter()
                .filter_map(|s| s.as_i64())
                .map(|s| s as i32)
                .collect()
        })
        .unwrap_or_default();
    if regions.len() > 32 {
        return Err(Error::new(
            "invalid_arguments",
            "regions: at most 32 strategic region ids",
        ));
    }
    let mut out = json!({"settings": SETTINGS,
        "cohesion_choices": ctx.cohesion.map(|n| json!({"count": n, "never_moves": n - 1, "source": "NMilitary.PLAN_COHESION_WEIGHTS"}))});
    let Some(mut ch) = channel() else {
        out["unavailable"] =
            json!("the in-process module is not loaded or has no typed read-backs on this build");
        return Ok(out);
    };
    let flags = ch.hello.get("typed_reads").cloned().unwrap_or_default();
    let mut read = |cmd: &str, list: &[(u64, String)]| -> Value {
        if list.is_empty() || flags[cmd].as_bool() != Some(true) {
            return Value::Null;
        }
        let objs: Vec<String> = list.iter().take(32).map(|(a, _)| hex(*a)).collect();
        match ch.call_raw(json!({"op":"typed_read","cmd":cmd,"objs":objs.join(",")})) {
            Ok(r) if r["values"].is_array() => Value::Array(
                list.iter()
                    .take(32)
                    .zip(r["values"].as_array().unwrap_or(&vec![]))
                    .map(|((a, n), v)| json!({"address": hex(*a), "name": n, "value": v}))
                    .collect(),
            ),
            Ok(r) => json!({"unavailable": r["reason"]}),
            Err(e) => json!({"unavailable": e.message}),
        }
    };
    out["groups_cohesion"] = read("typed.cohesion", &ctx.groups);
    out["lines_convert"] = read("typed.line_convert", &ctx.lines);
    if !regions.is_empty() {
        let s: Vec<String> = regions.iter().map(i32::to_string).collect();
        out["ground_crews"] = match ch.call_raw(json!({"op":"typed_crews","regions":s.join(",")})) {
            Ok(r) if r["crews"].is_array() => r["crews"].clone(),
            Ok(r) => json!({"unavailable": r["reason"]}),
            Err(e) => json!({"unavailable": e.message}),
        };
    }
    Ok(out)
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
        &["setting", "target", "value", "request_id", "lease_token"],
    )?;
    let mut rd = channel().ok_or_else(|| Error::new("not_yet_built", "hoi4_setting needs the in-process module with its typed read-backs (there is no mouse path); nothing was sent"))?;
    let ctx = context(process);
    let cell = std::cell::RefCell::new(&mut rd);
    let a = ask(args, &ctx, &|a| {
        read_now(&mut cell.borrow_mut(), a).ok().flatten()
    })?;
    let Some(mut ch) = inproc::route("typed") else {
        return Err(Error::new("not_yet_built", "hoi4_setting posts only through the in-process module's typed family (HOI4_BACKEND=inprocess with typed opted in, until S-TYPED passes); nothing was sent"));
    };
    let objs = [a.obj];
    let req = super::inproc_units::request(a.op, &objs, &[], &a.vals, None)?;
    let id = super::string(args, "request_id")?;
    let token = super::string(args, "lease_token")?;
    let epoch = guard.observe(process)?.epoch;
    authority.authorize(token, &epoch)?;
    let what = json!({"kind":"setting","setting":a.setting,"target":args.get("target"),"value":args.get("value")});
    let mut reply = Value::Null;
    let refused = std::cell::Cell::new(false);
    let ask2 = a.clone();
    let mut settle = || -> Result<super::journal::Outcome> {
        if refused.get() {
            return Ok(super::journal::Outcome::Unchanged(
                json!({"refused_by_game_check": true}),
            ));
        }
        let mut c = channel()
            .ok_or_else(|| Error::new("in_process_unavailable", "the typed read is gone"))?;
        Ok(settled(&ask2, read_now(&mut c, &ask2)?))
    };
    let mut dispatch = || {
        authority.authorize(token, &epoch)?;
        let body = ch.post_raw(req.clone())?;
        match super::inproc_units::routed(body, "this setting now (the game's own check)") {
            inproc::Routed::Done(body) => {
                reply = body;
                Ok(())
            }
            inproc::Routed::Refused(what) => {
                refused.set(true);
                Err(inproc::refused_error(&what))
            }
            inproc::Routed::Gui => Err(Error::new("in_process_unavailable", "the module did not post it (see its log); there is no mouse path, so nothing was sent")),
        }
    };
    let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
    Ok(json!({"receipt": receipt, "in_process": reply}))
}

pub(super) fn tools() -> Vec<Value> {
    vec![
        json!({"name": TOOL, "description": "Read-only: the base game's per-object settings that hoi4_setting changes, as the game holds them now, through the in-process module (our own objects only). groups_cohesion: each of our armies and army groups with its battle-plan cohesion index; cohesion_choices: how many the running game defines (NMilitary.PLAN_COHESION_WEIGHTS, mods alike; the last never moves units). lines_convert: each production line's 'convert existing equipment' toggle (1/0). ground_crews (with regions: up to 32 strategic air region ids): whether we keep the air panel's More Ground Crews in each. unavailable says why when the module is not loaded.", "inputSchema": {"type": "object", "properties": {"regions": {"type": "array", "items": {"type": "integer"}, "maxItems": 32}}, "additionalProperties": false}}),
        json!({"name": ACT, "description": "Change one base-game setting of OUR objects with the game's own command (the button's), through the in-process module's typed family (HOI4_BACKEND=inprocess with typed opted in until S-TYPED passes; no mouse path, otherwise not_yet_built, nothing sent). setting cohesion: target an army or army group (name or address from hoi4_settings), value the cohesion index; line_convert: target a production line (equipment key or address), value true/false; ground_crews: target a strategic air region id, value true (buy the air panel's More Ground Crews there: command power for an efficiency boost) / false (cancel). Typed refusals before any post: target_unknown (lists ours), target_ambiguous, nothing_to_change, definition_unavailable, invalid_arguments; the game's own check decides the rest (refused_by_game_check: e.g. not enough command power). Journalled; verified from the game's own value after the command (the field the command's execution writes, or the game's ground-crew lookup).", "inputSchema": {"type": "object", "properties": {"setting": {"type": "string", "enum": SETTINGS}, "target": {"type": ["string", "integer"]}, "value": {"type": ["integer", "boolean"]}, "request_id": {"type": "string"}, "lease_token": {"type": "string"}}, "required": ["setting", "target", "value", "request_id", "lease_token"], "additionalProperties": false}}),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::journal::Outcome;
    use super::*;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }
    fn ctx() -> Ctx {
        Ctx {
            groups: vec![
                (0x7000, "1. Armee".into()),
                (0x7100, "Heeresgruppe Nord".into()),
            ],
            lines: vec![(0x9000, "infantry_equipment_1".into())],
            cohesion: Some(4),
        }
    }

    #[test]
    fn the_cohesion_choices_come_from_the_defines_and_later_files_win() {
        let a = "NMilitary = { PLAN_COHESION_WEIGHTS = { 1.0, 40.0, 80.0, 100.0 }, -- comment\n X = 1 }".to_string();
        assert_eq!(cohesion_count(std::slice::from_ref(&a)), Some(4));
        let m = "NDefines.NMilitary.PLAN_COHESION_WEIGHTS = { 1.0, 50.0, 100.0 }".to_string();
        assert_eq!(cohesion_count(&[a, m]), Some(3));
        assert_eq!(cohesion_count(&["nothing".into()]), None);
    }

    #[test]
    fn every_setting_is_validated_before_anything_is_sent() {
        let none = |_: &Ask| None;
        let a = ask(
            &args(json!({"setting":"cohesion","target":"heeresgruppe nord","value":2})),
            &ctx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (a.op, a.obj, a.vals.clone()),
            ("typed.cohesion", 0x7100, vec![2])
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"cohesion","target":"0x7000","value":3})),
                &ctx(),
                &none
            )
            .unwrap()
            .obj,
            0x7000
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"cohesion","target":"x","value":1})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "target_unknown"
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"cohesion","target":"1. Armee","value":4})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        let mut c = ctx();
        c.cohesion = None;
        assert_eq!(
            ask(
                &args(json!({"setting":"cohesion","target":"1. Armee","value":1})),
                &c,
                &none
            )
            .unwrap_err()
            .code,
            "definition_unavailable"
        );
        let l = ask(
            &args(json!({"setting":"line_convert","target":"infantry_equipment_1","value":true})),
            &ctx(),
            &none,
        )
        .unwrap();
        assert_eq!((l.op, l.obj, l.want), ("typed.line_convert", 0x9000, 1));
        let g = ask(
            &args(json!({"setting":"ground_crews","target":42,"value":true})),
            &ctx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (g.op, g.obj, g.vals.clone(), g.region),
            ("typed.ground_crews", 0, vec![42, 1], Some(42))
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"ground_crews","target":"-1","value":true})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"paint","target":"1","value":1})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        let same = |_: &Ask| Some(2);
        assert_eq!(
            ask(
                &args(json!({"setting":"cohesion","target":"1. Armee","value":2})),
                &ctx(),
                &same
            )
            .unwrap_err()
            .code,
            "nothing_to_change"
        );
        let dup = Ctx {
            groups: vec![(1, "A".into()), (2, "a".into())],
            ..ctx()
        };
        assert_eq!(
            ask(
                &args(json!({"setting":"cohesion","target":"A","value":1})),
                &dup,
                &none
            )
            .unwrap_err()
            .code,
            "target_ambiguous"
        );
    }

    #[test]
    fn the_read_back_proves_the_setting() {
        let a = ask(
            &args(json!({"setting":"cohesion","target":"1. Armee","value":1})),
            &ctx(),
            &|_| None,
        )
        .unwrap();
        assert!(matches!(settled(&a, Some(1)), Outcome::Reached(_)));
        assert!(matches!(settled(&a, Some(0)), Outcome::Unknown));
        assert!(matches!(settled(&a, None), Outcome::TargetAbsent(_)));
    }

    #[test]
    fn the_tools_name_every_setting() {
        let t = tools();
        assert_eq!(
            t[1]["inputSchema"]["properties"]["setting"]["enum"],
            json!(SETTINGS)
        );
    }
}
