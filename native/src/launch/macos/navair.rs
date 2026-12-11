//! Seat T2 (10 Dec): fleet and air wing settings that had no tool, one read and one act tool over the module's
//! `typed_navair` family. Each setting is the game's own command (the one its button posts), validated before anything
//! is sent, journalled, and verified from the game itself (the field the command's own execution stores, found per build
//! by the module in that execution, read from our own objects only):
//!
//! * `engagement`: a task force's engagement rule (CSetNavyEngagementCommand). The choices are the fleet panel's
//!   `SHIP_ENGAGEMENT_BUTTON_AGGRESSIVENESS_<n>` entries of the running game's localisation (value n - 1). The game keeps
//!   at least the mission's own minimum (a strike force always engages).
//! * `underway`: a task force's underway replenishment on/off (CNavySetUnderwayReplenishmentCommand).
//! * `auto_reinforce`: a task force's automatic reinforcement on/off (CSetTaskForceAutoReinforcementCommand).
//! * `day_night`: an air wing's mission period (CStratAirDayNightCommand): the index of the wing panel's period table
//!   (day, night, day and night).
//! * `auto_home`: a fleet's automatic home base on/off (CAutomateHomebaseForFleetCommand).
//! * `home_base`: a fleet's home base, one of our naval bases by province (CSetFleetHomeBaseCommand, seat T's module row
//!   `typed.fleet_home`, family `typed`). Read back: the fleet's home port in the fleet read.
//! * `hq_admiral`: an admiral of ours to one of our naval headquarters (CAssignAdmiralToNavyHeadquarter, the module's
//!   `navyhq.admiral` row, family `navyhq`). Read back: the headquarters' admiral in the headquarters read.
//! * `wing_priority`: an air wing's reinforcement priority (CSetWingReinforcementPriorityCommand): 0 up to the running
//!   game's `NCountry.REINFORCEMENT_AIRBASE_PRIORITY_COUNT` (the command's own "can do" bound).
//! * `reserve`: a whole fleet set as a reserve fleet (CSetAsReserveFleetCommand, as the fleet panel's button posts it for a
//!   fleet). The game moves its task forces into a new reserve fleet; read back: every one of those task forces (by
//!   address) shows the reserve mission in the fleet read. Leaving reserve is choosing another mission (the naval
//!   mission tool).
//! * `aggressiveness`: an air wing's mission aggressiveness (CStratAirChangeAggressivnessCommand): the index into the
//!   running game's `NAir.AGGRESSION_THRESHOLD` (the wing keeps flying while its strength is at least that share).
use super::inproc::{self, Channel};
use crate::error::{Error, Result};
use crate::xlayout::{self, fld};
use serde_json::{json, Map, Value};

pub(super) const TOOL: &str = "hoi4_navair_settings";
pub(super) const ACT: &str = "hoi4_navair_setting";
const SETTINGS: [&str; 10] = [
    "engagement",
    "underway",
    "auto_reinforce",
    "auto_home",
    "home_base",
    "hq_admiral",
    "day_night",
    "aggressiveness",
    "wing_priority",
    "reserve",
];
/// The wing panel's period table, by index (the engine's table of these localisation keys, read from 1.19.4.1 to
/// 1.20.1.0): the value the command carries is the position here.
const PERIOD_KEYS: [&str; 3] = [
    "AIRWING_MISSION_DAY_SINGLE",
    "AIRWING_MISSION_NIGHT_SINGLE",
    "AIRWING_MISSION_DAY_NIGHT_SINGLE",
];
const ENGAGEMENT_KEY: &str = "SHIP_ENGAGEMENT_BUTTON_AGGRESSIVENESS_";

fn op_of(setting: &str) -> Option<&'static str> {
    Some(match setting {
        "engagement" => "typed_navair.engagement",
        "underway" => "typed_navair.underway",
        "auto_reinforce" => "typed_navair.auto_reinforce",
        "day_night" => "typed_navair.day_night",
        "aggressiveness" => "typed_navair.aggressiveness",
        "auto_home" => "typed_navair.auto_home",
        "home_base" => "typed.fleet_home",
        "hq_admiral" => "navyhq.admiral",
        "wing_priority" => "typed_navair.wing_priority",
        "reserve" => "typed_navair.reserve",
        _ => return None,
    })
}
fn on_task_forces(setting: &str) -> bool {
    matches!(setting, "engagement" | "underway" | "auto_reinforce")
}
fn on_fleets(setting: &str) -> bool {
    matches!(setting, "auto_home" | "home_base" | "reserve")
}
/// The module family that posts the op (home_base is seat T's `typed` row).
fn family(op: &str) -> &str {
    op.split('.').next().unwrap_or(op)
}

/// The air aggressiveness levels of the running game: the entries of `AGGRESSION_THRESHOLD` (later files win).
pub(super) fn aggression_thresholds(texts: &[String]) -> Option<Vec<f64>> {
    let mut n = None;
    for t in texts {
        let mut rest = t.as_str();
        while let Some(at) = rest.find("AGGRESSION_THRESHOLD") {
            rest = &rest[at + "AGGRESSION_THRESHOLD".len()..];
            let Some(body) = rest
                .trim_start()
                .strip_prefix('=')
                .map(str::trim_start)
                .and_then(|s| s.strip_prefix('{'))
            else {
                continue;
            };
            let Some(end) = body.find('}') else { break };
            let v: Vec<f64> = body[..end]
                .split(',')
                .filter_map(|s| s.trim().parse::<f64>().ok())
                .collect();
            if !v.is_empty() {
                n = Some(v);
            }
        }
    }
    n
}

/// An integer define of the running game (`KEY = n`, later files win).
pub(super) fn define_int(texts: &[String], key: &str) -> Option<i64> {
    let mut n = None;
    for t in texts {
        let mut rest = t.as_str();
        while let Some(at) = rest.find(key) {
            let before = rest[..at].chars().next_back();
            rest = &rest[at + key.len()..];
            if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                continue;
            }
            let Some(v) = rest.trim_start().strip_prefix('=') else {
                continue;
            };
            let digits: String = v
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(v) = digits.parse() {
                n = Some(v);
            }
        }
    }
    n
}

/// The engagement rules of the running game: `SHIP_ENGAGEMENT_BUTTON_AGGRESSIVENESS_1..n` (a contiguous run).
pub(super) fn engagement_rules(found: &std::collections::HashMap<String, String>) -> Vec<String> {
    let mut out = Vec::new();
    for n in 1..=16 {
        match found.get(&format!("{ENGAGEMENT_KEY}{n}")) {
            Some(t) => out.push(t.clone()),
            None => break,
        }
    }
    out
}

fn hex(v: u64) -> String {
    format!("0x{v:x}")
}
fn parse_hex(s: &str) -> Option<u64> {
    u64::from_str_radix(s.trim().trim_start_matches("0x"), 16)
        .ok()
        .filter(|v| *v != 0)
}

/// Our task forces and wings as the reads give them (address, name), and the game's choices.
#[derive(Clone, Debug, Default)]
pub(super) struct Ctx {
    /// (address, "fleet / task force")
    pub task_forces: Vec<(u64, String)>,
    pub wings: Vec<(u64, String)>,
    /// (address, name) and each fleet's home port province (same order)
    pub fleets: Vec<(u64, String)>,
    pub homes: Vec<Option<i32>>,
    /// our naval bases' provinces
    pub bases: Vec<i32>,
    /// each fleet's task forces (same order as `fleets`)
    pub fleet_tfs: Vec<Vec<u64>>,
    /// our naval headquarters (item address, the admiral's name or None) and our admirals (address, name)
    pub hqs: Vec<(u64, Option<String>)>,
    pub admirals: Vec<(u64, String)>,
    pub engagement: Vec<String>,
    pub aggression: Option<Vec<f64>>,
    pub periods: Vec<String>,
    /// NCountry.REINFORCEMENT_AIRBASE_PRIORITY_COUNT
    pub wing_priorities: Option<i64>,
}

/// What one act call asks, checked before anything is sent (pure).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ask {
    pub setting: &'static str,
    pub op: &'static str,
    pub obj: u64,
    pub vals: Vec<i64>,
    /// the command's second object (hq_admiral: the headquarters item)
    pub obj2: Option<u64>,
    /// reserve: the fleet's task forces when asked (the read-back follows them into the new reserve fleet)
    pub members: Vec<u64>,
    /// the value the read-back must show
    pub want: i64,
}

/// A target by address, by full "fleet / task force" name, or by its own (task force or wing) name when unique.
fn pick(list: &[(u64, String)], target: &str, what: &str) -> Result<u64> {
    if let Some(a) = parse_hex(target).filter(|a| list.iter().any(|(x, _)| x == a)) {
        return Ok(a);
    }
    let t = target.trim();
    let own = |n: &str| n.rsplit(" / ").next().unwrap_or(n).to_string();
    let mut hits: Vec<u64> = list
        .iter()
        .filter(|(_, n)| n.eq_ignore_ascii_case(t))
        .map(|(a, _)| *a)
        .collect();
    if hits.is_empty() {
        hits = list
            .iter()
            .filter(|(_, n)| own(n).eq_ignore_ascii_case(t))
            .map(|(a, _)| *a)
            .collect();
    }
    match hits.len() {
        1 => Ok(hits[0]),
        0 => Err(Error::new(
            "target_unknown",
            format!(
                "{target:?} is none of our {what} ({}); nothing was sent",
                if list.is_empty() {
                    "we have none".to_string()
                } else {
                    list.iter()
                        .take(12)
                        .map(|(a, n)| format!("{n} {}", hex(*a)))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ),
        )),
        _ => Err(Error::new(
            "target_ambiguous",
            format!("several of our {what} are named {target:?}: name one by its address or as \"fleet / task force\"; nothing was sent"),
        )),
    }
}

fn index_value(value: Option<&Value>, n: usize, what: &str) -> Result<i64> {
    value
        .and_then(Value::as_i64)
        .filter(|v| *v >= 0 && (*v as usize) < n)
        .ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                format!(
                    "value: {what} 0..{} (hoi4_navair_settings lists them)",
                    n.saturating_sub(1)
                ),
            )
        })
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
    let Some(op) = op_of(setting) else {
        return Err(Error::new(
            "invalid_arguments",
            format!("setting: one of {}", SETTINGS.join(", ")),
        ));
    };
    let setting = SETTINGS
        .iter()
        .copied()
        .find(|s| *s == setting)
        .unwrap_or_default();
    let target = args.get("target").and_then(Value::as_str).ok_or_else(|| {
        Error::new(
            "invalid_arguments",
            "target: a task force or an air wing (name or address from hoi4_navair_settings)",
        )
    })?;
    let value = args.get("value");
    if setting == "hq_admiral" {
        let hq = parse_hex(target)
            .filter(|a| ctx.hqs.iter().any(|(x, _)| x == a))
            .or_else(|| target.trim().parse::<usize>().ok().and_then(|i| ctx.hqs.get(i)).map(|(x, _)| *x))
            .ok_or_else(|| {
                Error::new(
                    "target_unknown",
                    format!("{target:?} is none of our {} naval headquarters (index or address from hoi4_navair_settings); nothing was sent", ctx.hqs.len()),
                )
            })?;
        let who = value.and_then(Value::as_str).ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "value: one of our admirals (name or address)",
            )
        })?;
        let adm = pick(&ctx.admirals, who, "admirals")?;
        let a = Ask {
            setting,
            op,
            obj: adm,
            vals: Vec::new(),
            obj2: Some(hq),
            members: Vec::new(),
            want: adm as i64,
        };
        if current(&a) == Some(a.want) {
            return Err(Error::new(
                "nothing_to_change",
                format!("{who} already holds that headquarters; nothing was sent"),
            ));
        }
        return Ok(a);
    }
    let v = match setting {
        "reserve" => {
            if value.and_then(Value::as_bool) != Some(true) {
                return Err(Error::new(
                    "invalid_arguments",
                    "value: true (a fleet leaves reserve by taking another mission: the naval mission tool)",
                ));
            }
            RESERVE_CODE
        }
        "engagement" => {
            if ctx.engagement.is_empty() {
                return Err(Error::new(
                    "definition_unavailable",
                    "the game's engagement rules (SHIP_ENGAGEMENT_BUTTON_AGGRESSIVENESS_<n>) were not read; nothing was sent",
                ));
            }
            index_value(value, ctx.engagement.len(), "an engagement rule index")?
        }
        "aggressiveness" => {
            let n = ctx.aggression.as_ref().map(Vec::len).ok_or_else(|| {
                Error::new(
                    "definition_unavailable",
                    "the game's NAir.AGGRESSION_THRESHOLD define was not read; nothing was sent",
                )
            })?;
            index_value(value, n, "an aggressiveness index")?
        }
        "day_night" => index_value(value, PERIOD_KEYS.len(), "a period index")?,
        "wing_priority" => {
            let n = ctx.wing_priorities.filter(|n| *n > 0).ok_or_else(|| {
                Error::new(
                    "definition_unavailable",
                    "the game's NCountry.REINFORCEMENT_AIRBASE_PRIORITY_COUNT define was not read; nothing was sent",
                )
            })?;
            index_value(value, n as usize, "a reinforcement priority")?
        }
        "home_base" => {
            let p = value
                .and_then(Value::as_i64)
                .filter(|p| *p > 0)
                .ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "value: the province id of one of our naval bases",
                    )
                })?;
            if !ctx.bases.contains(&(p as i32)) {
                return Err(Error::new(
                    "target_unknown",
                    format!(
                        "province {p} holds none of our naval bases ({}); nothing was sent",
                        ctx.bases
                            .iter()
                            .take(16)
                            .map(i32::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ));
            }
            p
        }
        _ => i64::from(
            value
                .and_then(Value::as_bool)
                .ok_or_else(|| Error::new("invalid_arguments", "value: true or false"))?,
        ),
    };
    let obj = if on_task_forces(setting) {
        pick(&ctx.task_forces, target, "task forces")?
    } else if on_fleets(setting) {
        pick(&ctx.fleets, target, "fleets")?
    } else {
        pick(&ctx.wings, target, "air wings")?
    };
    // home_base: the province, and the command's second payload 0 (the fleet's task forces are not sent there)
    let vals = match setting {
        "home_base" => vec![v, 0],
        "reserve" => Vec::new(),
        _ => vec![v],
    };
    let members = if setting == "reserve" {
        let i = ctx
            .fleets
            .iter()
            .position(|(a, _)| *a == obj)
            .unwrap_or(usize::MAX);
        let m = ctx.fleet_tfs.get(i).cloned().unwrap_or_default();
        if m.is_empty() {
            return Err(Error::new(
                "nothing_to_change",
                "the fleet has no task force; nothing was sent",
            ));
        }
        m
    } else {
        Vec::new()
    };
    let a = Ask {
        setting,
        op,
        obj,
        vals,
        obj2: None,
        members,
        want: v,
    };
    if current(&a) == Some(a.want) {
        return Err(Error::new(
            "nothing_to_change",
            format!("{} already shows {}; nothing was sent", a.setting, a.want),
        ));
    }
    Ok(a)
}

/// The read-back after the post: the game's own value against the asked one. An engagement rule the game raised to
/// the mission's minimum is reported as such (the post took effect, the game kept its floor).
pub(super) fn settled(a: &Ask, before: Option<i64>, now: Option<i64>) -> super::journal::Outcome {
    use super::journal::Outcome;
    let row = json!({"setting": a.setting, "target": hex(a.obj), "headquarters": a.obj2.map(hex), "read": now, "before": before});
    match now {
        Some(v) if v == a.want => Outcome::Reached(row),
        Some(v) if a.setting == "engagement" && v > a.want && Some(v) != before => {
            Outcome::Reached(
                json!({"setting": a.setting, "target": hex(a.obj), "read": v, "before": before,
                "raised_by_game": "the task force's mission keeps a higher minimum engagement"}),
            )
        }
        Some(_) => Outcome::Unknown,
        // F92b (live J3): an unreadable value is no proof the target is gone (a reserve fleet's task forces move into
        // a new fleet; a headquarters read that names no admiral of ours): re-read until the window ends
        None => Outcome::Unknown,
    }
}

fn channel() -> Option<Channel> {
    if inproc::os_unavailable().is_some() {
        return None;
    }
    let ch = Channel::connect()?;
    ch.hello
        .get("navair_reads")
        .is_some_and(Value::is_object)
        .then_some(ch)
}

/// A fleet's home port province from the fleet read (None: no such fleet of ours now).
fn home_now(process: &dyn crate::platform::Process, obj: u64) -> Result<Option<i64>> {
    let (fleets, objs) = (
        super::navalact::own_fleets(process)?,
        super::inproc_navy::objects(process)?,
    );
    if !super::inproc_navy::same_shape(&fleets, &objs) {
        return Ok(None);
    }
    Ok(fleets
        .iter()
        .zip(&objs.fleets)
        .find(|(_, (a, _))| *a == obj)
        .and_then(|(f, _)| f.home_port.as_ref().map(|p| i64::from(p.province))))
}

/// Our naval headquarters as the game holds them (item address, admiral name).
fn hqs_now(process: &dyn crate::platform::Process) -> Result<Vec<(u64, Option<String>)>> {
    let hqs = super::ui::read(process, |r, image| {
        let (country, _) = crate::economy::own_production(r, image)?;
        super::naval::headquarters(r, country)
    })?;
    Ok(hqs.into_iter().map(|h| (h.item, h.admiral)).collect())
}

/// F92b (live J3): the headquarters slot holds the admiral's CHARACTER handle. CAssignAdmiralToNavyHeadquarter's
/// execution (1.19.4.1 0x10094e470, 1.20.1.0 0x10094f480) resolves the leader's +0xd78 (its character) and the slot
/// setter (1.20.1.0 0x100dcdd70) stores that object's handle at slot +0x8. The fleet read's admiral match compares the
/// leader's own handle (+0x8), so the headquarters read named every assigned admiral "unknown".
const NAVY_LEADER: xlayout::Class = xlayout::Class::new("CNavyLeader", 0);
const LEADER_CHARACTER: u64 = 0xd78;
const BUILDING_ITEM: xlayout::Class = xlayout::Class::new("CCustomizableBuildingItem", 0);
const ITEM_ADMIRAL_SLOT: u64 = 0x40;
const ADMIRAL_SLOT: xlayout::Class = xlayout::Class::new("CCustomizableBuildingLeaderSlot", 0);
const SLOT_HELD: u64 = 0x8;

/// The admiral (one of `admirals`, by character handle) a headquarters slot holds: Some(0) vacant, None when the
/// held handle is none of ours (no proof either way).
fn admiral_held(held: &[u8], characters: &[(u64, Vec<u8>)]) -> Option<i64> {
    if held.iter().all(|b| *b == 0) {
        return Some(0);
    }
    let mut hits = characters.iter().filter(|(_, c)| c.as_slice() == held);
    match (hits.next(), hits.next()) {
        (Some((x, _)), None) => Some(*x as i64),
        _ => None,
    }
}

/// The admiral the headquarters (`a.obj2`, its building item) holds now: the address of ours; 0 = vacant.
fn hq_now(process: &dyn crate::platform::Process, a: &Ask) -> Result<Option<i64>> {
    let Some(hq) = a.obj2 else { return Ok(None) };
    if !hqs_now(process)?.iter().any(|(x, _)| *x == hq) {
        return Ok(None);
    }
    let admirals = super::inproc_navy::objects(process)?.admirals;
    super::ui::read(process, |r, _| {
        let abi = r.string_abi();
        let slot = r.u64(hq + fld(abi, &BUILDING_ITEM, ITEM_ADMIRAL_SLOT)?)?;
        if slot == 0 {
            return Ok(None);
        }
        let held = r.read(slot + fld(abi, &ADMIRAL_SLOT, SLOT_HELD)?, 8)?;
        let mut chars = Vec::new();
        for (leader, _) in &admirals {
            chars.push((
                *leader,
                r.read(leader + fld(abi, &NAVY_LEADER, LEADER_CHARACTER)?, 8)?,
            ));
        }
        Ok(admiral_held(&held, &chars))
    })
}

/// The reserve mission's code: the fleet read's own name for it.
const RESERVE_CODE: i64 = 8;
fn reserve_code_checked() -> bool {
    super::naval::mission_name(RESERVE_CODE as i32) == Some("reserve")
}

/// reserve: RESERVE_CODE when every listed task force of ours shows the reserve mission, else the first other mission
/// (None: one of them is no longer ours).
fn members_now(process: &dyn crate::platform::Process, members: &[u64]) -> Result<Option<i64>> {
    let (fleets, objs) = (
        super::navalact::own_fleets(process)?,
        super::inproc_navy::objects(process)?,
    );
    if !super::inproc_navy::same_shape(&fleets, &objs) {
        return Ok(None);
    }
    let mut code = std::collections::HashMap::new();
    for (f, (_, tfs)) in fleets.iter().zip(&objs.fleets) {
        for (t, a) in f.task_forces.iter().zip(tfs) {
            code.insert(*a, i64::from(t.mission_code));
        }
    }
    let mut out = RESERVE_CODE;
    for m in members {
        match code.get(m) {
            None => return Ok(None),
            Some(c) if *c != RESERVE_CODE && out == RESERVE_CODE => out = *c,
            _ => {}
        }
    }
    Ok(Some(out))
}

/// The game's value of the asked setting now: the module's read-back, the fleet read for home_base, or the
/// headquarters read for hq_admiral.
fn value_now(
    process: &dyn crate::platform::Process,
    ch: &mut Channel,
    a: &Ask,
) -> Result<Option<i64>> {
    if a.setting == "home_base" {
        return home_now(process, a.obj);
    }
    if a.setting == "hq_admiral" {
        return hq_now(process, a);
    }
    if a.setting == "reserve" {
        return members_now(process, &a.members);
    }
    read_now(ch, a)
}

/// F92b: which check refused, as the module names it (the command class's own "can do"); never a bare refusal.
fn game_check_named(body: &Value) -> String {
    body.get("reason")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
        .map_or_else(
            || "the game's own check refused; the module named no check".to_string(),
            str::to_string,
        )
}

/// The module's read of the asked value (None: not one of ours, or no read on this build).
fn read_now(ch: &mut Channel, a: &Ask) -> Result<Option<i64>> {
    let reply = ch.call_raw(json!({"op":"navair_read","cmd":a.op,"objs":hex(a.obj)}))?;
    if let Some(why) = reply["reason"].as_str() {
        return Err(Error::new(
            "in_process_unavailable",
            format!("the {} read: {why}", a.setting),
        ));
    }
    Ok(reply["values"][0].as_i64())
}

fn context(process: &dyn crate::platform::Process) -> Ctx {
    let mut c = Ctx::default();
    // JV1d: a part that fails is noted (crate::xlayout::note_failed_read; ui::read notes its own), so an empty
    // fleets / task_forces / wings list from a failure answers read_failed on a build whose fields moved
    let objects = super::inproc_navy::objects(process);
    if let Err(e) = &objects {
        crate::xlayout::note_failed_read(e);
    }
    if let (Ok(fleets), Ok(objs)) = (super::navalact::own_fleets(process), objects) {
        if !super::inproc_navy::same_shape(&fleets, &objs) {
            crate::xlayout::note_failed_read(&Error::new(
                "invalid_shape",
                format!(
                    "the module's fleets ({}) and the memory read's ({}) differ in shape",
                    objs.fleets.len(),
                    fleets.len()
                ),
            ));
        } else {
            for (f, (fa, tfs)) in fleets.iter().zip(&objs.fleets) {
                c.fleets.push((*fa, f.name.clone()));
                c.homes.push(f.home_port.as_ref().map(|p| p.province));
                c.fleet_tfs.push(tfs.clone());
                for (t, a) in f.task_forces.iter().zip(tfs) {
                    c.task_forces.push((*a, format!("{} / {}", f.name, t.name)));
                }
            }
        }
    }
    if let Ok(b) = super::ui::read(process, super::naval::naval_base_provinces) {
        c.bases = b;
    }
    if let Ok(h) = hqs_now(process) {
        c.hqs = h;
    }
    if let Ok(o) = super::inproc_navy::objects(process) {
        c.admirals = o.admirals;
    }
    if let Ok((_, wings)) = super::airact::own(process) {
        c.wings = wings
            .iter()
            .filter(|w| w.address != 0)
            .map(|w| (w.address, w.name.clone()))
            .collect();
    }
    if let Ok(dir) = super::mgmt::game_dir(process) {
        let texts = super::volunteers::define_texts(&dir);
        c.aggression = aggression_thresholds(&texts);
        c.wing_priorities = define_int(&texts, "REINFORCEMENT_AIRBASE_PRIORITY_COUNT");
        let keys: Vec<String> = (1..=16).map(|n| format!("{ENGAGEMENT_KEY}{n}")).collect();
        let mut all: Vec<&str> = keys.iter().map(String::as_str).collect();
        all.extend(PERIOD_KEYS);
        let found = super::loc::lookup(&dir, &all);
        c.engagement = engagement_rules(&found);
        c.periods = PERIOD_KEYS
            .iter()
            .map(|k| found.get(*k).cloned().unwrap_or_else(|| k.to_string()))
            .collect();
    }
    c
}

fn choices(ctx: &Ctx) -> Value {
    json!({
        "engagement": ctx.engagement.iter().enumerate().map(|(i, t)| json!({"value": i, "name": t})).collect::<Vec<_>>(),
        "day_night": ctx.periods.iter().enumerate().map(|(i, t)| json!({"value": i, "name": t})).collect::<Vec<_>>(),
        "aggressiveness": ctx.aggression.as_ref().map(|v| v.iter().enumerate()
            .map(|(i, t)| json!({"value": i, "flies_while_strength_at_least": t})).collect::<Vec<_>>()),
        "wing_priority": ctx.wing_priorities.map(|n| (0..n).collect::<Vec<_>>()),
        "reserve": [true],
        "underway": [false, true], "auto_reinforce": [false, true], "auto_home": [false, true],
        "home_base": ctx.bases,
        "hq_admiral": ctx.admirals.iter().map(|(a, n)| json!({"address": hex(*a), "name": n})).collect::<Vec<_>>(),
        "source": "the running game's localisation (engagement, periods), NAir.AGGRESSION_THRESHOLD and NCountry.REINFORCEMENT_AIRBASE_PRIORITY_COUNT (wing_priority: 0 lowest)",
    })
}

pub(super) fn call(
    process: &dyn crate::platform::Process,
    args: &Map<String, Value>,
) -> Result<Value> {
    super::allowed(args, &[])?;
    let ctx = context(process);
    let mut out = json!({"settings": SETTINGS, "choices": choices(&ctx)});
    let Some(mut ch) = channel() else {
        out["unavailable"] =
            json!("the in-process module is not loaded or has no navair read-backs on this build");
        return Ok(out);
    };
    let flags = ch.hello.get("navair_reads").cloned().unwrap_or_default();
    let mut read = |cmd: &str, list: &[(u64, String)]| -> Option<Vec<Value>> {
        if list.is_empty() || flags[cmd].as_bool() != Some(true) {
            return None;
        }
        let objs: Vec<String> = list.iter().take(32).map(|(a, _)| hex(*a)).collect();
        match ch.call_raw(json!({"op":"navair_read","cmd":cmd,"objs":objs.join(",")})) {
            Ok(r) => r["values"].as_array().cloned(),
            Err(_) => None,
        }
    };
    let mut rows = |list: &[(u64, String)], keys: &[&str]| -> Vec<Value> {
        let cols: Vec<(String, Option<Vec<Value>>)> = keys
            .iter()
            .map(|s| (s.to_string(), read(op_of(s).unwrap_or_default(), list)))
            .collect();
        list.iter()
            .take(32)
            .enumerate()
            .map(|(i, (a, n))| {
                let mut row = json!({"address": hex(*a), "name": n});
                for (k, v) in &cols {
                    row[k] = v
                        .as_ref()
                        .and_then(|v| v.get(i))
                        .cloned()
                        .unwrap_or(Value::Null);
                }
                row
            })
            .collect()
    };
    out["task_forces"] = json!(rows(
        &ctx.task_forces,
        &["engagement", "underway", "auto_reinforce"]
    ));
    out["wings"] = json!(rows(
        &ctx.wings,
        &["day_night", "aggressiveness", "wing_priority"]
    ));
    let mut fl = rows(&ctx.fleets, &["auto_home"]);
    for ((row, home), tfs) in fl.iter_mut().zip(&ctx.homes).zip(&ctx.fleet_tfs) {
        row["home_base"] = json!(home);
        row["reserve"] = json!(members_now(process, tfs)
            .ok()
            .flatten()
            .map(|c| c == RESERVE_CODE));
    }
    out["fleets"] = json!(fl);
    out["naval_headquarters"] = json!(ctx
        .hqs
        .iter()
        .enumerate()
        .map(|(i, (a, n))| json!({"index": i, "address": hex(*a), "hq_admiral": n}))
        .collect::<Vec<_>>());
    if ctx.task_forces.len() > 32 || ctx.wings.len() > 32 {
        out["truncated"] = json!("the first 32 task forces and wings are read");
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
    let mut rd = channel().ok_or_else(|| {
        Error::new(
            "not_yet_built",
            "hoi4_navair_setting needs the in-process module with its navair read-backs (there is no mouse path); nothing was sent",
        )
    })?;
    let ctx = context(process);
    if args.get("setting").and_then(Value::as_str) == Some("reserve") && !reserve_code_checked() {
        return Err(Error::new(
            "definition_unavailable",
            "the fleet read names no reserve mission; nothing was sent",
        ));
    }
    let cell = std::cell::RefCell::new(&mut rd);
    let before = std::cell::Cell::new(None);
    let a = ask(args, &ctx, &|a| {
        let v = value_now(process, &mut cell.borrow_mut(), a).ok().flatten();
        before.set(v);
        v
    })?;
    let before = before.get();
    let Some(mut ch) = inproc::route(family(a.op)) else {
        return Err(Error::new(
            "not_yet_built",
            format!("hoi4_navair_setting {} posts only through the in-process module's {} family (HOI4_BACKEND=inprocess with it opted in, until S-TYPED passes); nothing was sent", a.setting, family(a.op)),
        ));
    };
    let objs = [a.obj];
    let req = super::inproc_units::request(a.op, &objs, &[], &a.vals, a.obj2)?;
    let id = super::string(args, "request_id")?;
    let token = super::string(args, "lease_token")?;
    let epoch = guard.observe(process)?.epoch;
    authority.authorize(token, &epoch)?;
    let what = json!({"kind":"navair_setting","setting":a.setting,"target":args.get("target"),"value":args.get("value")});
    let mut reply = Value::Null;
    let refused = std::cell::Cell::new(false);
    let named = std::cell::RefCell::new(String::new());
    let ask2 = a.clone();
    let mut settle = || -> Result<super::journal::Outcome> {
        if refused.get() {
            return Ok(super::journal::Outcome::Unchanged(
                json!({"refused_by_game_check": true, "check": named.borrow().clone()}),
            ));
        }
        let mut c = channel()
            .ok_or_else(|| Error::new("in_process_unavailable", "the navair read is gone"))?;
        Ok(settled(&ask2, before, value_now(process, &mut c, &ask2)?))
    };
    let mut dispatch = || {
        authority.authorize(token, &epoch)?;
        let body = ch.post_raw(req.clone())?;
        let why = game_check_named(&body);
        match super::inproc_units::routed(body, &why) {
            inproc::Routed::Done(body) => {
                reply = body;
                Ok(())
            }
            inproc::Routed::Refused(what) => {
                refused.set(true);
                named.borrow_mut().clone_from(&what);
                Err(inproc::refused_error(&what))
            }
            inproc::Routed::Gui => Err(Error::new(
                "in_process_unavailable",
                "the module did not post it (see its log); there is no mouse path, so nothing was sent",
            )),
        }
    };
    let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
    Ok(json!({"receipt": receipt, "in_process": reply}))
}

pub(super) fn tools() -> Vec<Value> {
    vec![
        json!({"name": TOOL, "description": "Read-only: our task forces' and air wings' settings that hoi4_navair_setting changes, as the game holds them now, through the in-process module (our own objects only). task_forces: each (\"fleet / task force\", address) with engagement (rule index), underway (replenishment 1/0) and auto_reinforce (1/0); fleets: each with auto_home (automatic home base 1/0), home_base (the home port's province) and reserve (every task force on the reserve mission); naval_headquarters: each (index, address) with hq_admiral (the admiral it holds, null = vacant); wings: each with day_night (period index), aggressiveness (index) and wing_priority (reinforcement priority). choices: the running game's options: engagement rules from its localisation (SHIP_ENGAGEMENT_BUTTON_AGGRESSIVENESS_<n>, value n-1), periods (day, night, day and night), aggressiveness levels from NAir.AGGRESSION_THRESHOLD (a wing flies while its strength is at least that share), home_base: our naval bases' provinces, hq_admiral: our admirals. A null value: no read-back on this build. unavailable says why when the module is not loaded.", "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}}),
        json!({"name": ACT, "description": "Change one setting of OUR task force or air wing with the game's own command (the panel button's), through the in-process module's typed_navair family (HOI4_BACKEND=inprocess with typed_navair opted in until S-TYPED passes; no mouse path, otherwise not_yet_built, nothing sent). setting engagement (target a task force: name, \"fleet / task force\" or address; value the rule index; the game keeps a mission's minimum, e.g. a strike force always engages: reported raised_by_game), underway or auto_reinforce (task force; true/false), auto_home (target a fleet: name or address; true/false), home_base (fleet; value the province of one of our naval bases; posted through the typed family), reserve (target a fleet; value true: the whole fleet becomes a reserve fleet, as the fleet panel's button; leaving reserve is another mission), hq_admiral (target a naval headquarters: index or address; value one of our admirals by name or address; posted through the navyhq family), day_night (target an air wing; value the period index), aggressiveness (air wing; value the level index), wing_priority (air wing; value 0..REINFORCEMENT_AIRBASE_PRIORITY_COUNT-1). Typed refusals before any post: target_unknown (lists ours), target_ambiguous, nothing_to_change, definition_unavailable, invalid_arguments; the game's own check decides the rest (refused_by_game_check). Journalled; verified from the game's own value after the command (the field the command's execution writes).", "inputSchema": {"type": "object", "properties": {"setting": {"type": "string", "enum": SETTINGS}, "target": {"type": "string"}, "value": {"type": ["integer", "boolean", "string"]}, "request_id": {"type": "string"}, "lease_token": {"type": "string"}}, "required": ["setting", "target", "value", "request_id", "lease_token"], "additionalProperties": false}}),
    ]
}

#[cfg(test)]
mod tests {
    use super::super::journal::Outcome;
    use super::*;

    #[test]
    fn a_headquarters_admiral_is_matched_by_character_handle() {
        let chars = vec![
            (0x900, vec![1, 0, 0, 0, 7, 0, 0, 0]),
            (0x910, vec![2, 0, 0, 0, 7, 0, 0, 0]),
        ];
        assert_eq!(admiral_held(&[2, 0, 0, 0, 7, 0, 0, 0], &chars), Some(0x910));
        assert_eq!(admiral_held(&[0; 8], &chars), Some(0));
        assert_eq!(admiral_held(&[9, 0, 0, 0, 7, 0, 0, 0], &chars), None);
    }

    #[test]
    fn a_game_refusal_is_named() {
        let named = game_check_named(
            &json!({"reason":"the game's own check refused: CSetNavyEngagementCommand \"can do\" (vtable +0x50) returned false"}),
        );
        assert!(named.contains("CSetNavyEngagementCommand"));
        assert!(game_check_named(&json!({"reason":""})).contains("named no check"));
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }
    fn ctx() -> Ctx {
        Ctx {
            task_forces: vec![
                (0x7000, "Hochseeflotte / Kampfgruppe 1".into()),
                (0x7100, "U-Boote / Rudel 1".into()),
            ],
            wings: vec![(0x9000, "1. Jagdgeschwader".into())],
            fleets: vec![(0x5000, "Hochseeflotte".into())],
            homes: vec![Some(6389)],
            bases: vec![6389, 241],
            fleet_tfs: vec![vec![0x7000, 0x7100]],
            hqs: vec![(0x6100, None), (0x6150, Some("Raeder".into()))],
            admirals: vec![(0x900, "Raeder".into()), (0x910, "Lütjens".into())],
            engagement: (1..=5).map(|n| format!("rule {n}")).collect(),
            aggression: Some(vec![0.0, 0.25, 0.5]),
            periods: PERIOD_KEYS.iter().map(|k| k.to_string()).collect(),
            wing_priorities: Some(3),
        }
    }

    #[test]
    fn the_choices_come_from_the_game_files_and_later_files_win() {
        let a =
            "NAir = { AGGRESSION_THRESHOLD = { 0.0, 0.25, 0.5 }, -- comment\n X = 1 }".to_string();
        assert_eq!(
            aggression_thresholds(std::slice::from_ref(&a)),
            Some(vec![0.0, 0.25, 0.5])
        );
        let m = "NDefines.NAir.AGGRESSION_THRESHOLD = { 0.1, 0.9 }".to_string();
        assert_eq!(aggression_thresholds(&[a, m]), Some(vec![0.1, 0.9]));
        assert_eq!(aggression_thresholds(&["nothing".into()]), None);
        let d = "NCountry = {\n REINFORCEMENT_AIRBASE_PRIORITY_COUNT = 3,\n X_REINFORCEMENT_AIRBASE_PRIORITY_COUNT = 9 }".to_string();
        assert_eq!(
            define_int(
                std::slice::from_ref(&d),
                "REINFORCEMENT_AIRBASE_PRIORITY_COUNT"
            ),
            Some(3),
            "a longer name is another define"
        );
        let m = "NDefines.NCountry.REINFORCEMENT_AIRBASE_PRIORITY_COUNT = 4".to_string();
        assert_eq!(
            define_int(&[d, m], "REINFORCEMENT_AIRBASE_PRIORITY_COUNT"),
            Some(4)
        );
        let mut f = std::collections::HashMap::new();
        for n in [1, 2, 3, 5] {
            f.insert(format!("{ENGAGEMENT_KEY}{n}"), format!("r{n}"));
        }
        assert_eq!(
            engagement_rules(&f),
            vec!["r1", "r2", "r3"],
            "a contiguous run from 1"
        );
    }

    #[test]
    fn every_setting_is_validated_before_anything_is_sent() {
        let none = |_: &Ask| None;
        let a = ask(
            &args(json!({"setting":"engagement","target":"rudel 1","value":0})),
            &ctx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (a.op, a.obj, a.vals.clone()),
            ("typed_navair.engagement", 0x7100, vec![0])
        );
        let full = ask(
            &args(
                json!({"setting":"underway","target":"Hochseeflotte / Kampfgruppe 1","value":true}),
            ),
            &ctx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (full.op, full.obj, full.want),
            ("typed_navair.underway", 0x7000, 1)
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"auto_reinforce","target":"0x7000","value":false})),
                &ctx(),
                &none
            )
            .unwrap()
            .obj,
            0x7000
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"engagement","target":"rudel 1","value":5})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"engagement","target":"1. Jagdgeschwader","value":1})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "target_unknown",
            "a wing is no task force"
        );
        let d = ask(
            &args(json!({"setting":"day_night","target":"1. Jagdgeschwader","value":1})),
            &ctx(),
            &none,
        )
        .unwrap();
        assert_eq!((d.op, d.obj, d.want), ("typed_navair.day_night", 0x9000, 1));
        assert_eq!(
            ask(
                &args(json!({"setting":"day_night","target":"1. Jagdgeschwader","value":3})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"aggressiveness","target":"1. Jagdgeschwader","value":2})),
                &ctx(),
                &none
            )
            .unwrap()
            .op,
            "typed_navair.aggressiveness"
        );
        let mut c = ctx();
        c.aggression = None;
        c.engagement.clear();
        assert_eq!(
            ask(
                &args(json!({"setting":"aggressiveness","target":"1. Jagdgeschwader","value":1})),
                &c,
                &none
            )
            .unwrap_err()
            .code,
            "definition_unavailable"
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"engagement","target":"rudel 1","value":1})),
                &c,
                &none
            )
            .unwrap_err()
            .code,
            "definition_unavailable"
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"paint","target":"x","value":1})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"underway","target":"rudel 1","value":1})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments",
            "a toggle takes true/false"
        );
        let same = |_: &Ask| Some(2);
        assert_eq!(
            ask(
                &args(json!({"setting":"engagement","target":"rudel 1","value":2})),
                &ctx(),
                &same
            )
            .unwrap_err()
            .code,
            "nothing_to_change"
        );
        let h = ask(
            &args(json!({"setting":"home_base","target":"Hochseeflotte","value":241})),
            &ctx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (h.op, h.obj, h.vals.clone(), family(h.op)),
            ("typed.fleet_home", 0x5000, vec![241, 0], "typed")
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"home_base","target":"Hochseeflotte","value":999})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "target_unknown",
            "not one of our naval bases"
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"home_base","target":"Rudel 1","value":241})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "target_unknown",
            "a task force is no fleet"
        );
        let ah = ask(
            &args(json!({"setting":"auto_home","target":"0x5000","value":true})),
            &ctx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (ah.op, family(ah.op)),
            ("typed_navair.auto_home", "typed_navair")
        );
        let q = ask(
            &args(json!({"setting":"hq_admiral","target":"0","value":"Lütjens"})),
            &ctx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (q.op, q.obj, q.obj2, q.want, family(q.op)),
            ("navyhq.admiral", 0x910, Some(0x6100), 0x910, "navyhq")
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"hq_admiral","target":"0x6150","value":"0x900"})),
                &ctx(),
                &none
            )
            .unwrap()
            .obj2,
            Some(0x6150)
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"hq_admiral","target":"2","value":"Raeder"})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "target_unknown"
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"hq_admiral","target":"0","value":"Dönitz"})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "target_unknown"
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"hq_admiral","target":"0","value":1})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        let held = |_: &Ask| Some(0x900);
        assert_eq!(
            ask(
                &args(json!({"setting":"hq_admiral","target":"1","value":"Raeder"})),
                &ctx(),
                &held
            )
            .unwrap_err()
            .code,
            "nothing_to_change"
        );
        let w = ask(
            &args(json!({"setting":"wing_priority","target":"1. Jagdgeschwader","value":2})),
            &ctx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (w.op, w.obj, w.vals.clone()),
            ("typed_navair.wing_priority", 0x9000, vec![2])
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"wing_priority","target":"1. Jagdgeschwader","value":3})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        let nodef = Ctx {
            wing_priorities: None,
            ..ctx()
        };
        assert_eq!(
            ask(
                &args(json!({"setting":"wing_priority","target":"1. Jagdgeschwader","value":0})),
                &nodef,
                &none
            )
            .unwrap_err()
            .code,
            "definition_unavailable"
        );
        let rs = ask(
            &args(json!({"setting":"reserve","target":"Hochseeflotte","value":true})),
            &ctx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (rs.op, rs.obj, rs.vals.clone(), rs.members.clone(), rs.want),
            (
                "typed_navair.reserve",
                0x5000,
                vec![],
                vec![0x7000, 0x7100],
                RESERVE_CODE
            )
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"reserve","target":"Hochseeflotte","value":false})),
                &ctx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        let in_reserve = |_: &Ask| Some(RESERVE_CODE);
        assert_eq!(
            ask(
                &args(json!({"setting":"reserve","target":"Hochseeflotte","value":true})),
                &ctx(),
                &in_reserve
            )
            .unwrap_err()
            .code,
            "nothing_to_change"
        );
        let empty = Ctx {
            fleet_tfs: vec![vec![]],
            ..ctx()
        };
        assert_eq!(
            ask(
                &args(json!({"setting":"reserve","target":"Hochseeflotte","value":true})),
                &empty,
                &none
            )
            .unwrap_err()
            .code,
            "nothing_to_change"
        );
        assert!(
            reserve_code_checked(),
            "the fleet read calls code 8 reserve"
        );
        let dup = Ctx {
            task_forces: vec![(1, "A / X".into()), (2, "B / x".into())],
            ..ctx()
        };
        assert_eq!(
            ask(
                &args(json!({"setting":"underway","target":"X","value":true})),
                &dup,
                &none
            )
            .unwrap_err()
            .code,
            "target_ambiguous"
        );
        assert_eq!(
            ask(
                &args(json!({"setting":"underway","target":"b / x","value":true})),
                &dup,
                &none
            )
            .unwrap()
            .obj,
            2
        );
    }

    #[test]
    fn the_read_back_proves_the_setting() {
        let a = ask(
            &args(json!({"setting":"engagement","target":"rudel 1","value":0})),
            &ctx(),
            &|_| None,
        )
        .unwrap();
        assert!(matches!(settled(&a, Some(3), Some(0)), Outcome::Reached(_)));
        assert!(
            matches!(settled(&a, Some(4), Some(2)), Outcome::Reached(_)),
            "raised to the mission's minimum"
        );
        assert!(
            matches!(settled(&a, Some(2), Some(2)), Outcome::Unknown),
            "unchanged is no proof"
        );
        assert!(matches!(settled(&a, None, None), Outcome::Unknown));
        let u = ask(
            &args(json!({"setting":"underway","target":"rudel 1","value":true})),
            &ctx(),
            &|_| None,
        )
        .unwrap();
        assert!(matches!(settled(&u, Some(0), Some(0)), Outcome::Unknown));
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
