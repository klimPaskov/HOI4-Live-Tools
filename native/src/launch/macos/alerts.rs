//! The game's own alert icons (top bar): what a human player sees as the row of warnings.
//! Read-only. Each alert window under the top bar root (interface manager +0x188, root +0x68)
//! is a `global_alerticon_window` whose `icon` button draws one frame of
//! GFX_global_alert_icons (70 frames); the button's sprite holds the frame plus one at +0x34
//! (mapped live 5 November 2026: every label below was read from the game tooltip of its icon).
use super::ui::read;
use crate::{
    error::{Error, Result},
    game, gui_tree,
    memory::Reader,
    platform::Process,
    xlayout::{fld, Class},
};
use serde_json::{json, Value};

const TOPBAR_SLOT: u64 = 0x188;
const TOPBAR_ROOT: u64 = 0x68;
const BUTTON_SPRITE: u64 = 0xe0;
const SPRITE_FRAME: u64 = 0x34;
const IDLER_MANAGER: u64 = 0x670;
const SPRITE_X: u64 = 0xb0;
const IDLER: Class = Class::new("CInGameIdler", 0x35089d8);
const MANAGER: Class = Class::new("idler.manager", 0);
const TOPBAR: Class = Class::new("CTopBar", 0x3697918);
const BUTTON: Class = Class::new("CButtonStandard", 0x36b9738);
const SPRITE: Class = Class::new("CSprite", 0x36cc528);

/// Name of a frame of GFX_global_alert_icons where the icon identifies the alert, with what
/// to do about it. Unlisted frames are reported by their frame number only.
pub(super) fn label(frame: u32) -> Option<(&'static str, &'static str)> {
    Some(match frame {
        1 => ("no_national_focus", "no focus is running: hoi4_focus_start"),
        2 => ("at_war", "we are at war"),
        7 => ("free_dockyards", "idle dockyards: naval production lines"),
        8 => (
            "missing_equipment_production",
            "logistics requests equipment nothing produces: hoi4_production_add",
        ),
        9 => (
            "modify_government",
            "a law, advisor or idea can be picked: hoi4_politics_options",
        ),
        10 => (
            "unfulfilled_import_requests",
            "an import request is not filled: hoi4_trade / hoi4_auto_import",
        ),
        21 => (
            "air_wings_without_mission",
            "air wings have no mission or region: hoi4_air_mission",
        ),
        26 => (
            "no_divisions_in_training",
            "nothing is training: hoi4_train {template, count, deploy_state_id} (templates: hoi4_division_templates; deploy_state_id: an own state with a land route to the front, hoi4_states with the own tag)",
        ),
        30 => (
            "resistance",
            "resistance is high in occupied states: hoi4_occupation",
        ),
        39 => (
            "unassigned_divisions",
            "divisions are in no army: hoi4_army_assign / hoi4_army_create",
        ),
        42 => (
            "decisions_available",
            "decisions can be taken: hoi4_decisions_list",
        ),
        43 => (
            "events_or_decisions_timeout",
            "events or decisions are about to time out: hoi4_events / hoi4_decisions_list",
        ),
        51 => (
            "not_enough_garrison",
            "not enough manpower or equipment for garrisons",
        ),
        53 => (
            "doctrines_available",
            "a doctrine can be unlocked: hoi4_doctrines",
        ),
        54 => (
            "modify_officer_corps",
            "a high command or military advisor can be picked: hoi4_politics_options",
        ),
        57 => (
            "mio_traits",
            "military industrial organisation traits can be unlocked: hoi4_mios",
        ),
        67 => (
            "admiral_assignable",
            "an admiral can be assigned to a naval headquarters (the building, not a fleet): no tool fills a headquarters yet (gap navy.hq_admiral); hoi4_fleet_admiral {fleet, list:true} / {fleet, admiral} leads fleets only",
        ),
        // Named from the game's tooltips on 6 Nov 2026 (1.19.4.1).
        68 => (
            "insufficient_energy",
            "coal short of the energy demand (factories produce less): hoi4_trade_set resource coal, hoi4_auto_import, or build energy",
        ),
        29 => (
            "insufficient_resources",
            "resources missing for production (the tooltip names them): hoi4_trade / hoi4_trade_set or hoi4_auto_import",
        ),
        // Read from the hovered tooltip (17 Nov 2026, Germany 1936): "Outdated equipment in
        // production" over the start naval queue's Type II and Z1934 lines.
        34 => (
            "outdated_equipment_in_production",
            "a line makes an older model than the newest the country has: switch it (hoi4_design_set_production, variant 90%) or let it finish and remove it (start naval queue), per the plan's production entries",
        ),
        // The frames below are named from the sprite strip (gfx/interface/alerts/
        // global_alert_icons.dds) against the game's alert texts; hover to confirm a doubtful one.
        0 => ("research_slot_available", "a research slot is free: hoi4_research_start"),
        5 => (
            "free_civilian_factories",
            "civilian factories build nothing: hoi4_construction_add (or trade)",
        ),
        6 => (
            "free_military_factories",
            "military factories are on no line: hoi4_production_set on a short line (by need)",
        ),
        52 => (
            "operative_recruitable",
            "an operative can be recruited: hoi4_operative_recruit",
        ),
        59 => (
            "special_project_available",
            "a special project can start: hoi4_special_projects, hoi4_special_project_assign",
        ),
        // Named from the sprite strip of 1.20.1 (gfx/interface/alerts/global_alert_icons.dds):
        // frame 3 a division with a down arrow (the game's alert_deployment_ready), frames
        // 60-62 the raid crosshairs of the 1.20 raids (alert_raid_available, _launchable,
        // _detected in the executable's alert table). t1939o (27 Nov 2026): frame 60 stood
        // unlabelled 56 days. Hover to confirm.
        3 => (
            "deployment_ready",
            "divisions finished training wait to deploy: the training lane (hoi4_train with deploy_state_id)",
        ),
        60 => (
            "raid_available",
            "a raid can be planned (1.20 raids): no typed raid tool yet; the player decides",
        ),
        61 => (
            "raid_launchable",
            "a planned raid can be launched: no typed raid tool yet; the player decides",
        ),
        62 => ("raid_detected", "an enemy raid on us is detected"),
        // Named from the 1.20.1 sprite strip against the executable's alert names and the
        // game's alert texts (tools 165, 29 Nov 2026: w163b showed frames 4, 15, 17 and 49
        // unnamed for 108 days at war). Hover to confirm; each names its owning lane.
        4 => (
            "division_no_equipment",
            "divisions lack equipment (reinforcement waits on the stockpile): the production lane (hoi4_stockpile fielded_short, hoi4_production_set on the short line)",
        ),
        15 => (
            "few_manpower",
            "the manpower pool is low: the training lane and the conscription law (hoi4_politics_options; the plan's law row decides when)",
        ),
        17 => (
            "air_reserve_unused",
            "planes stand in the stockpile while wings could take them: the air lane (hoi4_air_wing_create or reinforce, the plan's air_plan deploy)",
        ),
        49 => (
            "no_crypto_is_being_decrypted",
            "no enemy cipher is being decrypted: the intelligence lane (hoi4_decryption; needs an agency)",
        ),
        63 => (
            "scientist_unassigned",
            "a facility has no scientist: hoi4_special_project_recruit / hoi4_special_project_assign",
        ),
        _ => return None,
    })
}

pub(super) fn tool() -> Value {
    json!({"name":"hoi4_alerts","description":"Read-only: the game's own alert icons in the top bar, left to right (what a human sees as the warning row): each with its icon frame and, where the icon identifies it, the alert name and what to do (e.g. no_national_focus, free_dockyards, missing_equipment_production, modify_government, air_wings_without_mission, no_divisions_in_training, unassigned_divisions, decisions_available, doctrines_available, resistance), plus its screen rect (\"at\"); hovering an icon shows the game tooltip. Use it every tick: every alert is work a strong player would not leave undone. No input, no lease.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}})
}

pub(super) fn alerts(process: &dyn Process) -> Result<Value> {
    read(process, |r, i| {
        list(r, i).map(|rows| json!({"alerts": rows, "count": rows.len()}))
    })
}

/// Screen rect `[x, y, w, h]` of the shown alert named `name`, if any.
pub(super) fn rect_of(r: &Reader<'_>, image: u64, name: &str) -> Result<Option<[i64; 4]>> {
    Ok(list(r, image)?.into_iter().find_map(|a| {
        (a["alert"].as_str() == Some(name))
            .then(|| {
                a["at"].as_array().map(|v| {
                    let n = |k: usize| v.get(k).and_then(Value::as_i64).unwrap_or(0);
                    [n(0), n(1), n(2), n(3)]
                })
            })
            .flatten()
    }))
}

fn list(r: &Reader<'_>, image: u64) -> Result<Vec<Value>> {
    let abi = r.string_abi();
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let manager = r.u64(idler + fld(abi, &IDLER, IDLER_MANAGER)?)?;
    let topbar = r.u64(manager + fld(abi, &MANAGER, TOPBAR_SLOT)?)?;
    let root = gui_tree::container(r, r.u64(topbar + fld(abi, &TOPBAR, TOPBAR_ROOT)?)?, image)?
        .ok_or_else(|| Error::new("invalid_gui", "Top bar root unavailable"))?;
    let mut found: Vec<(f32, u32, Option<[i32; 4]>)> = Vec::new();
    let mut stack = vec![(root, 0u32)];
    while let Some((object, depth)) = stack.pop() {
        for child in gui_tree::children(r, object)? {
            if gui_tree::name(r, child, image)?.as_deref() == Some("global_alerticon_window") {
                let Some(window) = gui_tree::container(r, child, image)? else {
                    continue;
                };
                let Some(icon) = gui_tree::child(r, image, window, "icon")? else {
                    continue;
                };
                if !gui_tree::shown(r, icon)? {
                    continue;
                }
                let sprite = r.u64(icon + fld(abi, &BUTTON, BUTTON_SPRITE)?)?;
                let stored = r.i32(sprite + fld(abi, &SPRITE, SPRITE_FRAME)?)?;
                if !(1..=70).contains(&stored) {
                    continue;
                }
                let x = f32::from_le_bytes(
                    r.read(sprite + fld(abi, &SPRITE, SPRITE_X)?, 4)?
                        .try_into()
                        .unwrap(),
                );
                let at = gui_tree::rect(r, image, icon, super::panelkit::GAME)
                    .ok()
                    .map(|g| [g.x, g.y, g.w, g.h]);
                found.push((x, (stored - 1) as u32, at));
            } else if depth < 6 {
                if let Some(inner) = gui_tree::container(r, child, image)? {
                    stack.push((inner, depth + 1));
                }
            }
        }
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(found
        .into_iter()
        .map(|(_, frame, at)| match label(frame) {
            Some((name, todo)) => json!({"frame": frame, "alert": name, "todo": todo, "at": at}),
            None => json!({"frame": frame, "alert": null, "todo": "unlabelled alert: hover it in game or check every domain", "at": at}),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_cover_the_common_alerts() {
        for f in [1, 7, 8, 9, 21, 26, 39, 42, 53] {
            assert!(label(f).is_some(), "{f}");
        }
        assert!(label(69).is_none());
    }
}
