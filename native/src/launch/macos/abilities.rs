//! Commander abilities (generals and field marshals), read from the game's files with a value judgement per
//! situation (engineer 110, 28 Nov 2026). The order itself (CTriggerAbilityCommand) is not issued yet: its layout
//! is known from the executable (below) and the module family is the next step; until then this read tells the
//! player and the executor which ability is worth its command power and why.
//!
//! The game's rules (1.20.1.0, common/abilities/*.txt `ability = { key = { type cost duration cooldown allowed
//! unit_modifiers } }`): `cost` is command power per day for each group of battalions the tooltip names
//! (ABILITY_TOOLTIP_DETAILED_COST "Base cost: VALUE (each for UNITS battalions)"), `duration` hours (-1 = until
//! cancelled), `cooldown` hours. Command power: BASE_MAX_COMMAND_POWER 80, BASE_COMMAND_POWER_GAIN 0.4 a day.
//! The ones that change a war (generic file): staff_office_plan planning_speed +4.0 (+400%, 0.12, 7 days);
//! rotating_reserves land_reinforce_rate +0.06 (0.12, 7 days); extra_suplies no_supply_grace 168 (0.2, 7 days,
//! cooldown 21 days); makeshift_bridges river attack +0.2 river crossing -0.4 penalty; siege_artillery fort attack
//! +0.2; deeper_dig_in dig_in_speed +6; force_attack offence +0.2 breakthrough +0.25 at org damage -100%,
//! strength damage +60% and no retreat; last_stand the same for defence.
//! DLC: no generic ability is gated on a DLC (the has_dlc lines in force_attack's `allowed` only choose which
//! national focuses exclude it); `dlc_in_allowed` lists any has_dlc an ability's `allowed` names.
//!
//! The order (static analysis of the 1.20 executable): CTriggerAbilityCommand, 0x68 bytes: tag +0x24, the ability
//! key (std::string) +0x28, the leaders (CPdxArray of handles) +0x40 count +0x4c, a flag +0x60; constructor
//! 0x100219b30 (cmd, CAbility*, &tag, const CPdxArray<handle>*, flag), can-do 0x10021a080 (looks the key up in the
//! ability database).
use crate::error::{Error, Result};
use crate::script::{self, Block, Entry, Val};
use serde_json::{json, Map, Value};
use std::path::Path;

pub(super) const TOOL: &str = "hoi4_army_abilities";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ability {
    pub key: String,
    pub kind: String,
    pub cost: f64,
    pub duration_h: i64,
    pub cooldown_h: i64,
    pub not_for_army_groups: bool,
    pub dlc_in_allowed: Vec<String>,
    /// Conditions on the country in `allowed` (a completed focus, a country flag, a tag, ...), as
    /// "key = value": no tool checks them here, so such an ability is never a best pick (live 115,
    /// 28 Nov 2026: Germany was offered Japan's staff plan and the quinine ability).
    pub country_requires: Vec<String>,
    pub modifiers: Vec<(String, f64)>,
    pub nested: Vec<(String, String, f64)>,
}

/// The situations the value rule judges in (any country, any mod: by what the modifiers do).
pub(super) const SITUATIONS: [&str; 7] = [
    "prepare_attack",
    "reinforce",
    "attack",
    "attack_river",
    "attack_fort",
    "defend",
    "short_supply",
];

pub(super) fn parse(entries: &[Entry]) -> Vec<Ability> {
    let mut out = Vec::new();
    for top in entries.all("ability") {
        for e in top.block() {
            let b = e.val.block();
            if b.is_empty() {
                continue;
            }
            let mut modifiers = Vec::new();
            let mut nested = Vec::new();
            for m in b.find_val("unit_modifiers").map(Val::block).unwrap_or(&[]) {
                match &m.val {
                    Val::Scalar(v) => {
                        if let Ok(n) = v.parse() {
                            modifiers.push((m.key.clone(), n));
                        }
                    }
                    Val::Block(inner) => {
                        for i in inner {
                            if let Some(n) = i.val.scalar().and_then(|v| v.parse().ok()) {
                                nested.push((m.key.clone(), i.key.clone(), n));
                            }
                        }
                    }
                }
            }
            let allowed = b.find_val("allowed").map(Val::block).unwrap_or(&[]);
            out.push(Ability {
                key: e.key.clone(),
                kind: b.text("type").unwrap_or("army_leader").to_string(),
                cost: b.number("cost").unwrap_or(0.0),
                duration_h: b.number("duration").unwrap_or(0.0) as i64,
                cooldown_h: b.number("cooldown").unwrap_or(0.0) as i64,
                not_for_army_groups: allowed.text("is_leading_army_group") == Some("no"),
                dlc_in_allowed: dlcs(allowed),
                country_requires: country_requires(allowed),
                modifiers,
                nested,
            });
        }
    }
    out
}

/// The unconditional conditions on the country of an `allowed` block: the entries of its OWNER
/// scope (and tag tests at its top) other than conditional wrappers (`if`, `else`, `limit`) and the
/// DLC tests. `NOT`, `OR` and the like count as one condition each.
fn country_requires(allowed: &[Entry]) -> Vec<String> {
    let mut out = Vec::new();
    // a block is written out in full (s126a: 22 entries read 'OR = {..}', the condition unseen)
    fn text(e: &Entry) -> String {
        match &e.val {
            Val::Scalar(v) => format!("{} = {}", e.key, v.trim_matches('"')),
            Val::Block(inner) => {
                let body: Vec<String> = inner.iter().map(text).collect();
                let full = format!("{} = {{ {} }}", e.key, body.join(" "));
                if full.chars().count() > 240 {
                    format!("{}...", full.chars().take(237).collect::<String>())
                } else {
                    full
                }
            }
        }
    }
    for e in allowed {
        let key = e.key.to_ascii_lowercase();
        if key == "tag" || key == "original_tag" {
            out.push(text(e));
        }
        if key == "owner" {
            for c in e.val.block() {
                let k = c.key.to_ascii_lowercase();
                if !matches!(k.as_str(), "if" | "else" | "else_if" | "limit" | "has_dlc") {
                    out.push(text(c));
                }
            }
        }
    }
    out
}

/// Every `has_dlc` named anywhere in a block (sorted, once each).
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

fn m(a: &Ability, key: &str) -> f64 {
    a.modifiers
        .iter()
        .filter(|(k, _)| k == key)
        .map(|(_, v)| v)
        .sum()
}
fn n(a: &Ability, scope: &str, key: &str) -> f64 {
    a.nested
        .iter()
        .filter(|(s, k, _)| s == scope && k == key)
        .map(|(_, _, v)| v)
        .sum()
}

/// What the ability buys in a situation, as a relative gain (0 = nothing), and its price beyond command power:
/// (gain, drawback). The gain is the modifier that situation needs, in the game's own units: planning speed for a
/// prepared attack, attack and breakthrough when attacking (a river's or a fort's own attack bonus on top), defence
/// and dig-in when defending, the days without supply when supply is short. A drawback (more strength lost, no
/// retreat) is named so the rule keeps such an ability for a battle that must be won.
pub(super) fn worth(a: &Ability, situation: &str) -> (f64, Option<String>) {
    let attack = m(a, "offence") + m(a, "army_attack_factor") + 0.5 * m(a, "breakthrough_factor");
    let gain = match situation {
        "prepare_attack" => m(a, "planning_speed"),
        "reinforce" => m(a, "land_reinforce_rate"),
        "attack" => attack,
        "attack_river" => attack + n(a, "river", "attack") - m(a, "river_crossing_factor") * 0.5,
        "attack_fort" => attack + n(a, "fort", "attack"),
        "defend" => {
            m(a, "defence")
                + m(a, "army_defence_factor")
                + 0.25 * m(a, "combat_entrenchment")
                + 0.02 * m(a, "dig_in_speed")
        }
        "short_supply" => m(a, "no_supply_grace") / 24.0,
        _ => 0.0,
    };
    let drawback = if m(a, "str_damage_multiplier") > 0.0 {
        Some(format!(
            "strength damage +{:.0}%{}",
            m(a, "str_damage_multiplier") * 100.0,
            if a.modifiers
                .iter()
                .any(|(k, _)| k.starts_with("cannot_retreat"))
            {
                ", no retreat"
            } else {
                ""
            }
        ))
    } else if m(a, "offence") < 0.0 {
        Some(format!("attack {:+.0}%", m(a, "offence") * 100.0))
    } else if m(a, "max_planning") < 0.0 {
        Some(format!(
            "max planning {:+.0}%",
            m(a, "max_planning") * 100.0
        ))
    } else {
        None
    };
    (gain.max(0.0), drawback)
}

/// The best ability for a situation: the highest gain per command power among those without a drawback, else
/// (only with `must_win`) the best with one.
pub(super) fn best<'a>(
    all: &'a [Ability],
    situation: &str,
    must_win: bool,
) -> Option<(&'a Ability, f64)> {
    let mut rows: Vec<(&Ability, f64, bool)> = all
        .iter()
        .filter(|a| a.kind == "army_leader" && a.cost > 0.0 && a.country_requires.is_empty())
        .map(|a| {
            let (g, d) = worth(a, situation);
            (a, g / a.cost, d.is_some())
        })
        .filter(|(_, v, d)| *v > 0.0 && (must_win || !d))
        .collect();
    rows.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.key.cmp(&y.0.key)));
    rows.first().map(|(a, v, _)| (*a, *v))
}

pub(super) fn answer(all: &[Ability], command_power: Option<f64>) -> Value {
    let rows: Vec<Value> = all
        .iter()
        .map(|a| {
            let worth_in: Map<String, Value> = SITUATIONS
                .iter()
                .filter_map(|s| {
                    let (g, d) = worth(a, s);
                    (g > 0.0).then(|| ((*s).to_string(), json!({"gain": (g * 1000.0).round() / 1000.0, "drawback": d})))
                })
                .collect();
            json!({
                "ability": a.key, "type": a.kind,
                "cost_per_day_per_battalion_group": a.cost,
                "duration_days": if a.duration_h < 0 { Value::Null } else { json!(a.duration_h as f64 / 24.0) },
                "until_cancelled": a.duration_h < 0,
                "cooldown_days": (a.cooldown_h > 0).then(|| a.cooldown_h as f64 / 24.0),
                "field_marshal_may_use": !a.not_for_army_groups,
                "dlc_in_allowed": a.dlc_in_allowed,
                "country_requires": a.country_requires,
                "unit_modifiers": a.modifiers.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<_, _>>(),
                "terrain_modifiers": a.nested.iter().map(|(s, k, v)| json!({"where": s, k: v})).collect::<Vec<_>>(),
                "worth": worth_in,
            })
        })
        .collect();
    let best_by: Map<String, Value> = SITUATIONS
        .iter()
        .map(|s| {
            (
                (*s).to_string(),
                best(all, s, false).map_or(Value::Null, |(a, v)| json!({"ability": a.key, "gain_per_cost": (v * 100.0).round() / 100.0})),
            )
        })
        .collect();
    json!({
        "command_power": command_power,
        "abilities": rows,
        "best_by_situation": best_by,
        "issue": "not built: the order (CTriggerAbilityCommand) has no tool yet; use the army card's ability buttons",
        "rule": "use the best ability of the army's situation while command power would otherwise sit at its cap; an ability with a drawback (more strength lost, no retreat) only for a battle that must be won",
    })
}

fn load(dir: &Path) -> Vec<Ability> {
    parse(&script::parse_dir(&dir.join("common/abilities")))
}

pub(super) fn call(
    process: &dyn crate::platform::Process,
    args: &Map<String, Value>,
) -> Result<Value> {
    super::allowed(args, &[])?;
    let dir = super::mgmt::game_dir(process)?;
    let all = script::cached(&dir, "abilities", load);
    if all.is_empty() {
        return Err(Error::new(
            "game_data_unavailable",
            "common/abilities holds no ability",
        ));
    }
    let cp = super::ui::read(process, super::country_status::command_power)
        .ok()
        .flatten();
    Ok(answer(&all, cp))
}

/// engineer 144: the longest key the module takes (its request carries the key as character codes).
const KEY_MAX: usize = 63;

/// engineer 144: what a trigger call asks, checked before any lease or post (pure): the ability's key (one of the
/// game's abilities) and 1..32 distinct leader names.
fn trigger_request(args: &Map<String, Value>, all: &[Ability]) -> Result<(String, Vec<String>)> {
    let key = args
        .get("trigger")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if key.is_empty()
        || key.len() > KEY_MAX
        || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(Error::new(
            "invalid_arguments",
            "trigger: an ability key of common/abilities (letters, digits, _; 1..63)",
        ));
    }
    if !all.iter().any(|a| a.key == key) {
        let keys: Vec<&str> = all.iter().map(|a| a.key.as_str()).collect();
        return Err(Error::new(
            "invalid_arguments",
            format!(
                "{key} is no ability of common/abilities ({}); nothing was sent",
                keys.join(", ")
            ),
        ));
    }
    let leaders: Vec<String> = args
        .get("leaders")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    if leaders.is_empty()
        || leaders.len() > 32
        || leaders
            .iter()
            .any(|l| l.trim().is_empty() || !seen.insert(l.as_str()))
    {
        return Err(Error::new(
            "invalid_arguments",
            "leaders: 1..32 distinct names of our generals or field marshals (hoi4_commanders)",
        ));
    }
    Ok((key, leaders))
}

/// engineer 144: a commander ability by the army card's own command (CTriggerAbilityCommand, module family
/// `ability`): ONE command for the named leaders, as the card posts it for its selection. The game's own check decides
/// (the ability allowed for these leaders, command power, cooldown) and its refusal is the reply
/// (refused_by_game_check, nothing posted). There is no mouse path: without the family the call is not built yet.
/// Read back (seat T3): the country's running abilities, a new entry after the post (an ability with a duration);
/// without the module's read, or for an ability without a duration, the module's posted count is the verdict. FAIR: only an
/// order the army card offers, for our own leaders.
pub(super) fn trigger(
    args: &Map<String, Value>,
    process: &(dyn crate::platform::Process + Send + Sync),
    guard: &mut super::Guard,
    authority: &super::InputAuthority,
    actions: &mut super::journal::GameJournal,
) -> Result<Value> {
    super::allowed(args, &["trigger", "leaders", "request_id", "lease_token"])?;
    let dir = super::mgmt::game_dir(process)?;
    let all = script::cached(&dir, "abilities", load);
    let (key, leaders) = trigger_request(args, &all)?;
    let Some(mut ch) = super::inproc::route("ability") else {
        return Err(Error::new(
            "not_yet_built",
            "hoi4_army_abilities trigger goes only through the in-process module's ability family (HOI4_BACKEND=inprocess with ability opted in, until S41-ABILITY); there is no mouse path; nothing was sent",
        ));
    };
    let mut objs = Vec::with_capacity(leaders.len());
    for name in &leaders {
        let address =
            super::units::snapshot(process, |r, i| super::units::leader_address(r, i, name))
                .map_err(|e| {
                    Error::new(
                        "unknown_leader",
                        format!(
                    "{name} is none of our generals or field marshals ({}); nothing was sent",
                    e.message
                ),
                    )
                })?;
        objs.push(address);
    }
    let vals: Vec<i64> = key.bytes().map(i64::from).collect();
    let req = super::inproc_units::request("ability.trigger", &objs, &[], &vals, None)?;
    let id = super::string(args, "request_id")?;
    let token = super::string(args, "lease_token")?;
    let epoch = guard.observe(process)?.epoch;
    authority.authorize(token, &epoch)?;
    let what = json!({"kind":"ability_trigger","ability":key,"leaders":leaders});
    let mut reply = Value::Null;
    let refused = std::cell::Cell::new(false);
    // seat T3: the country's running abilities around the post (an ability with a duration is listed while it runs)
    let lasting = all.iter().any(|a| a.key == key && a.duration_h != 0);
    let before = if lasting {
        super::landspec::running_abilities(&objs)
    } else {
        None
    };
    let mut settle = || -> Result<super::journal::Outcome> {
        Ok(if refused.get() {
            super::journal::Outcome::Unchanged(json!({"refused_by_game_check": true}))
        } else if let Some(b) = &before {
            match super::landspec::running_abilities(&objs)
                .and_then(|a| super::landspec::abilities_started(b, &a, &objs))
            {
                Some(v) => super::journal::Outcome::Reached(v),
                None => super::journal::Outcome::Unknown,
            }
        } else {
            super::journal::Outcome::Unobservable
        })
    };
    let mut dispatch = || {
        authority.authorize(token, &epoch)?;
        let body = ch.post_raw(req.clone())?;
        match super::inproc_units::routed(body, "this ability for these leaders now (allowed, command power, cooldown)") {
            super::inproc::Routed::Done(body) => {
                reply = body;
                Ok(())
            }
            super::inproc::Routed::Refused(what) => {
                refused.set(true);
                Err(super::inproc::refused_error(&what))
            }
            super::inproc::Routed::Gui => Err(Error::new(
                "in_process_unavailable",
                "the module did not post it (see its log); there is no mouse path for an ability, so nothing was sent",
            )),
        }
    };
    let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
    Ok(
        json!({"receipt":receipt,"in_process":reply,"verification":if before.is_some() { "the country's running abilities: a new entry for the order" } else { "posted (no running-ability read on this build, or an ability without a duration)" }}),
    )
}

pub(super) fn tool() -> Value {
    json!({"name": "hoi4_army_abilities", "description": "Read-only, no input: the commander abilities of the running game (common/abilities, mods included): per ability its command power cost per day (for each battalion group the game's tooltip names), duration, cooldown, whether a field marshal may use it, its unit modifiers, and its worth in each situation (prepare_attack: planning speed; reinforce: reinforce rate; attack, attack_river, attack_fort: attack and breakthrough plus the river's or fort's own bonus; defend: defence and dig-in; short_supply: days without supply), with the drawback named (more strength lost, no retreat, less attack); best_by_situation picks the highest gain per command power without a drawback among the abilities with no country condition (an ability whose allowed names a focus, flag or tag lists it in country_requires and is never picked: those conditions are not checked here); the current command power from the top bar. With `trigger` (an ability key) and `leaders` (1..32 of our generals or field marshals by name, hoi4_commanders) it USES the ability: ONE army-card command for those leaders through the in-process module's ability family (HOI4_BACKEND=inprocess with ability opted in until S41-ABILITY; no mouse path, so without the family it is refused not_yet_built, nothing sent); request_id and lease_token are then required. A key outside common/abilities is invalid_arguments and a name outside our leaders unknown_leader, both before any post; the game's own check decides the rest (the ability allowed for these leaders, command power, cooldown) and its refusal is the reply (refused_by_game_check, nothing posted). Verified when the country's running abilities (the module's read of the list the game's own start appends to) show a new entry after the post; an ability without a duration, or a build without that read, ends Unconfirmed on the posted count.", "inputSchema": {"type": "object", "properties": {"trigger": {"type": "string", "pattern": "^[A-Za-z0-9_]+$", "maxLength": 63}, "leaders": {"type": "array", "items": {"type": "string", "minLength": 1}, "minItems": 1, "maxItems": 32}, "request_id": {"type": "string"}, "lease_token": {"type": "string"}}, "additionalProperties": false}})
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "ability = {
      force_attack = { type = army_leader allowed = { is_leading_army_group = no OWNER = { if = { limit = { has_dlc = \"Waking the Tiger\" } } } } cost = 0.22 duration = 168
        unit_modifiers = { offence = 0.2 breakthrough_factor = 0.25 org_damage_multiplier = -1.0 str_damage_multiplier = 0.6 cannot_retreat_while_attacking = 1 } }
      staff_office_plan = { type = army_leader cost = 0.12 duration = 168 unit_modifiers = { planning_speed = 4.0 } }
      makeshift_bridges = { type = army_leader cost = 0.1 duration = 168 unit_modifiers = { river_crossing_factor = -0.4 river = { attack = 0.2 } } }
      probing_attack = { type = army_leader cost = 0.1 duration = -1 unit_modifiers = { dont_lose_dig_in_on_attack = 1.0 offence = -0.2 } }
      extra_suplies = { type = army_leader cost = 0.2 duration = 168 cooldown = 504 unit_modifiers = { no_supply_grace = 168 } }
      rotating_reserves = { type = army_leader cost = 0.12 duration = 168 unit_modifiers = { land_reinforce_rate = 0.06 } }
    }";

    #[test]
    fn a_trigger_names_a_known_ability_and_distinct_leaders_before_anything_is_sent() {
        let all = vec![super::Ability {
            key: "force_attack".into(),
            kind: "army_leader".into(),
            cost: 0.2,
            duration_h: 168,
            cooldown_h: 0,
            not_for_army_groups: false,
            dlc_in_allowed: vec![],
            country_requires: vec![],
            modifiers: vec![],
            nested: vec![],
        }];
        let args = |v: serde_json::Value| v.as_object().unwrap().clone();
        let ok = super::trigger_request(
            &args(serde_json::json!({"trigger":"force_attack","leaders":["Erwin Rommel","Heinz Guderian"]})),
            &all,
        )
        .unwrap();
        assert_eq!(ok.0, "force_attack");
        assert_eq!(ok.1.len(), 2);
        for bad in [
            serde_json::json!({"trigger":"no_such","leaders":["A"]}),
            serde_json::json!({"trigger":"force attack","leaders":["A"]}),
            serde_json::json!({"trigger":"force_attack","leaders":[]}),
            serde_json::json!({"trigger":"force_attack","leaders":["A","A"]}),
            serde_json::json!({"trigger":"force_attack"}),
        ] {
            let e = super::trigger_request(&args(bad.clone()), &all).unwrap_err();
            assert_eq!(e.code, "invalid_arguments", "{bad}");
        }
    }

    #[test]
    fn abilities_are_read_with_costs_durations_and_modifiers() {
        let all = parse(&script::parse(FILE));
        assert_eq!(all.len(), 6);
        let fa = &all[0];
        assert!(fa.not_for_army_groups && fa.cost == 0.22 && fa.duration_h == 168);
        assert_eq!(fa.dlc_in_allowed, vec!["Waking the Tiger".to_string()]);
        assert_eq!(all[2].nested, vec![("river".into(), "attack".into(), 0.2)]);
        assert_eq!(all[3].duration_h, -1);
        assert_eq!(all[4].cooldown_h, 504);
    }

    #[test]
    fn a_country_gated_ability_is_listed_but_never_picked() {
        let file = "ability = {
          staff_office_plan = { type = army_leader cost = 0.12 duration = 168 unit_modifiers = { planning_speed = 4.0 } }
          jap_better_staff_office_plan = { type = army_leader allowed = { is_border_war = no OWNER = { has_completed_focus = JAP_the_art_of_warfare } }
            cost = 0.06 duration = 168 unit_modifiers = { planning_speed = 4.0 } }
          quinine = { type = army_leader allowed = { OWNER = { has_country_flag = has_quinine } } cost = 0.1 duration = 168 unit_modifiers = { no_supply_grace = 168 } }
          either = { type = army_leader allowed = { OWNER = { OR = { tag = ITA has_completed_focus = ITA_x } } } cost = 0.1 duration = 168 unit_modifiers = { attack = 0.1 } }
        }";
        let all = parse(&script::parse(file));
        assert!(all[0].country_requires.is_empty());
        // s126a: a block condition is written out, not 'OR = {..}'
        assert_eq!(
            all[3].country_requires,
            vec!["OR = { tag = ITA has_completed_focus = ITA_x }".to_string()]
        );
        assert_eq!(
            all[1].country_requires,
            vec!["has_completed_focus = JAP_the_art_of_warfare".to_string()]
        );
        assert_eq!(
            all[2].country_requires,
            vec!["has_country_flag = has_quinine".to_string()]
        );
        assert_eq!(
            best(&all, "prepare_attack", false).unwrap().0.key,
            "staff_office_plan"
        );
        assert!(best(&all, "short_supply", false).is_none());
        // force_attack's OWNER holds only a conditional DLC test: no country condition
        assert!(parse(&script::parse(FILE))[0].country_requires.is_empty());
    }

    #[test]
    fn the_value_rule_picks_by_situation_and_keeps_drawbacks_for_battles_that_must_be_won() {
        let all = parse(&script::parse(FILE));
        assert_eq!(
            best(&all, "prepare_attack", false).unwrap().0.key,
            "staff_office_plan"
        );
        assert_eq!(
            best(&all, "attack_river", false).unwrap().0.key,
            "makeshift_bridges"
        );
        assert_eq!(
            best(&all, "short_supply", false).unwrap().0.key,
            "extra_suplies"
        );
        assert_eq!(
            best(&all, "reinforce", false).unwrap().0.key,
            "rotating_reserves"
        );
        // plain attack: only force_attack raises it, and it costs strength and retreat
        assert!(best(&all, "attack", false).is_none());
        assert_eq!(best(&all, "attack", true).unwrap().0.key, "force_attack");
        let (_, d) = worth(&all[3], "defend");
        assert_eq!(d.as_deref(), Some("attack -20%"));
        let a = answer(&all, Some(80.0));
        assert_eq!(
            a["best_by_situation"]["prepare_attack"]["ability"],
            "staff_office_plan"
        );
        assert_eq!(a["abilities"][4]["cooldown_days"], 21.0);
    }
}
