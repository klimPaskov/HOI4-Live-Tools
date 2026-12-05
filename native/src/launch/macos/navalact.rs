//! Naval orders with ordinary input on macOS (089EA519). Everything an expert does with the
//! navy through the Strategic Navy map mode (F2): a fleet card selects a fleet, the fleet panel's
//! entry button selects one task force, a mission button gives it its mission, a right click on a
//! sea region adds the region to the fleet's area of operation, the red remove button plus a right
//! click takes one away again. Fresh memory reads (task force mission code, fleet region list)
//! verify every step; nothing is ever retried after possible input.
//!
//! Routes mapped and verified live on 26 October 2026 (Germany, 15 October 1938, 1920x1080):
//! * F2 shows the fleet bar (`navy_leader_window`) and F2 again leaves it (each map-mode key toggles its slot);
//! * a fleet card (`portrait_frame`) opens the fleet panel; a task force entry's `select_btn`
//!   (label "Select" -> "Back") narrows the mission bar to that task force ("Missions - <name>");
//! * a mission button alone sets the task force's mission (patrol, strike force, convoy
//!   raiding, convoy escort, training, invasion support; hold = go to the closest port); the mission
//!   code at task force +0x36c read 1, 2, 3, 4, 7, 9 and 0 after the six clicks;
//! * a right click on a sea region with the fleet selected adds it to the fleet area (fleet +0x40,
//!   panel "Active in Regions"); `btn_remove_regions` (state 2 while armed, disarmed by the next
//!   right click) plus a right click removes it;
//! * a left click on a sea region (nothing selected) opens the region view whose `region_name`
//!   names the region; this is how a region is found on screen before anything is ordered.
use super::{
    naval::{self, Fleet},
    navalui::{self as nui, GAME},
    ui::{clear_notices, find_state, read, settled, wait},
};
use crate::{
    economy,
    error::{Error, Result},
    memory::Reader,
    platform::{game_input::GameInput, Process},
};
use serde_json::{json, Value};
use std::time::Duration;

/// (tool name, mission button, mission code, needs a fleet area of operation).
pub(super) const MISSIONS: [(&str, &str, i32, bool); 9] = [
    ("hold", "btn_mission0", 0, false),
    ("patrol", "btn_mission1", 1, true),
    ("strike_force", "btn_mission2", 2, true),
    ("convoy_raiding", "btn_mission3", 3, true),
    ("convoy_escort", "btn_mission4", 4, true),
    ("mine_laying", "btn_mission5", 5, true),
    ("mine_sweeping", "btn_mission6", 6, true),
    ("training", "btn_mission7", 7, true),
    ("invasion_support", "btn_mission9", 9, true),
];
const F2: u16 = 120;

pub(super) fn own_fleets(process: &dyn Process) -> Result<Vec<Fleet>> {
    read(process, |r, image| {
        let (country, _) = economy::own_production(r, image)?;
        naval::fleets(r, image, country)
    })
}

fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim().to_lowercase(), b.trim().to_lowercase());
    if a == b {
        return true;
    }
    // The fleet panel's title box holds at most 31 characters ("Comando Navale Ionio e Basso Ad"
    // for "Comando Navale Ionio e Basso Adriatico", live 6 Nov 2026): a cut title matches the full
    // name it starts.
    let (short, long) = if a.chars().count() < b.chars().count() {
        (a, b)
    } else {
        (b, a)
    };
    short.chars().count() >= 30 && long.starts_with(&short)
}

// ---- planning (pure, before any input) -------------------------------------------------------
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MissionPlan {
    pub fleet: String,
    pub task_force: String,
    pub mission: &'static str,
    pub button: &'static str,
    pub code: i32,
    pub before_code: i32,
    /// Fleet names in memory (= fleet card) order.
    pub order: Vec<String>,
    /// The fleet's task force names in panel order.
    pub fleet_task_forces: Vec<String>,
}
pub(super) fn find_task_force<'a>(
    fleets: &'a [Fleet],
    name: &str,
) -> Result<(usize, &'a Fleet, &'a naval::TaskForce)> {
    let mut hits = Vec::new();
    for (i, f) in fleets.iter().enumerate() {
        for t in &f.task_forces {
            if same_name(&t.name, name) {
                hits.push((i, f, t));
            }
        }
    }
    match hits.len() {
        0 => Err(Error::new(
            "task_force_unknown",
            format!(
                "No own task force named {name:?}; own task forces: {}",
                fleets
                    .iter()
                    .flat_map(|f| f.task_forces.iter().map(|t| t.name.as_str()))
                    .collect::<Vec<_>>()
                    .join(" | ")
            ),
        )),
        1 => Ok(hits.remove(0)),
        _ => Err(Error::new(
            "task_force_ambiguous",
            "Several own task forces carry this name",
        )),
    }
}
pub(super) fn plan_mission(
    fleets: &[Fleet],
    task_force: &str,
    mission: &str,
) -> Result<MissionPlan> {
    let Some(&(name, button, code, needs_area)) = MISSIONS.iter().find(|m| m.0 == mission) else {
        return Err(Error::new(
            "invalid_arguments",
            format!(
                "mission must be one of {}",
                MISSIONS.iter().map(|m| m.0).collect::<Vec<_>>().join(", ")
            ),
        ));
    };
    let (index, fleet, tf) = find_task_force(fleets, task_force)?;
    if index + 1 == fleets.len() && fleets.len() > 1 && tf.mission_code == 8 {
        return Err(Error::new(
            "reserve_fleet",
            "The reserve fleet's task force holds ships without orders; move ships into a real fleet first",
        ));
    }
    if tf.mission_code == code && code != 0 {
        return Err(Error::new(
            "nothing_to_change",
            format!("{} already has the {name} mission", tf.name),
        ));
    }
    if name == "hold" && tf.mission_code == 0 {
        return Err(Error::new(
            "nothing_to_change",
            format!("{} already holds (no mission)", tf.name),
        ));
    }
    if needs_area && fleet.regions.is_empty() {
        return Err(Error::new(
            "no_assigned_region",
            format!(
                "Fleet {:?} has no sea region of operation; add one with hoi4_fleet_region first",
                fleet.name
            ),
        ));
    }
    Ok(MissionPlan {
        fleet: fleet.name.clone(),
        task_force: tf.name.clone(),
        mission: name,
        button,
        code,
        before_code: tf.mission_code,
        order: fleets.iter().map(|f| f.name.clone()).collect(),
        fleet_task_forces: fleet.task_forces.iter().map(|t| t.name.clone()).collect(),
    })
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RegionPlan {
    pub fleet: String,
    pub region: String,
    pub state: i32,
    pub remove: bool,
    pub order: Vec<String>,
}
pub(super) fn plan_region(
    fleets: &[Fleet],
    fleet: &str,
    region: &str,
    state: i32,
    remove: bool,
) -> Result<RegionPlan> {
    let Some(f) = fleets.iter().find(|f| same_name(&f.name, fleet)) else {
        return Err(Error::new(
            "fleet_unknown",
            format!(
                "No own fleet named {fleet:?}; own fleets: {}",
                fleets
                    .iter()
                    .map(|f| f.name.trim())
                    .collect::<Vec<_>>()
                    .join(" | ")
            ),
        ));
    };
    if fleets.last().is_some_and(|l| std::ptr::eq(l, f))
        && fleets.len() > 1
        && f.task_forces.iter().all(|t| t.mission_code == 8)
    {
        return Err(Error::new(
            "reserve_fleet",
            "The reserve fleet takes no sea region",
        ));
    }
    let has = f.regions.iter().any(|(_, n)| same_name(n, region));
    if remove && !has {
        return Err(Error::new(
            "region_not_assigned",
            format!(
                "Fleet {:?} does not operate in {region:?}; its regions: {}",
                f.name,
                f.regions
                    .iter()
                    .map(|r| r.1.as_str())
                    .collect::<Vec<_>>()
                    .join(" | ")
            ),
        ));
    }
    if !remove && has {
        return Err(Error::new(
            "already_assigned",
            format!("Fleet {:?} already operates in {region:?}", f.name),
        ));
    }
    Ok(RegionPlan {
        fleet: f.name.clone(),
        region: region.trim().to_string(),
        state,
        remove,
        order: fleets.iter().map(|f| f.name.clone()).collect(),
    })
}

// ---- settlement (pure) -----------------------------------------------------------------------
pub(super) fn settle_mission(before: i32, now: Option<i32>, target: i32) -> super::settle::Verdict {
    use super::settle::Verdict;
    match now {
        Some(c) if c == target => Verdict::Reached,
        Some(c) if c == before => Verdict::Unchanged,
        Some(_) => Verdict::Diverged,
        None => Verdict::Unknown,
    }
}
/// A fleet's area changes only by this action: the region present (add) or absent (remove).
pub(super) fn settle_region(
    had: bool,
    has: Option<bool>,
    want_present: bool,
) -> super::settle::Verdict {
    use super::settle::Verdict;
    match has {
        Some(h) if h == want_present => Verdict::Reached,
        Some(h) if h == had => Verdict::Unchanged,
        Some(_) => Verdict::Diverged,
        None => Verdict::Unknown,
    }
}
pub(super) fn mission_code_now(process: &dyn Process, task_force: &str) -> Result<Option<i32>> {
    Ok(own_fleets(process)?
        .iter()
        .flat_map(|f| f.task_forces.iter())
        .find(|t| same_name(&t.name, task_force))
        .map(|t| t.mission_code))
}
pub(super) fn region_present_now(
    process: &dyn Process,
    fleet: &str,
    region: &str,
) -> Result<Option<bool>> {
    let canonical = canonical_region(process, region);
    Ok(own_fleets(process)?
        .iter()
        .find(|f| same_name(&f.name, fleet))
        .map(|f| {
            f.regions.iter().any(|(_, n)| {
                same_name(n, region) || canonical.as_deref().is_some_and(|c| same_name(n, c))
            })
        }))
}
/// The game's display name of the sea region `region` names (exact or a unique part), from the
/// game's or a mod's map and localisation files.
pub(super) fn canonical_region(process: &dyn Process, region: &str) -> Option<String> {
    let dir = process
        .identity()
        .and_then(|i| super::mapdata::game_dir(&i.exe).ok())?;
    let names = super::airread::region_names(&dir);
    let id = super::airact::pick_region(&names, region).ok()?;
    names.get(&id).cloned()
}

// ---- driving the navy UI ---------------------------------------------------------------------
pub(super) fn click_at(keys: &dyn GameInput, x: f64, y: f64) -> Result<()> {
    keys.click(GAME, x, y).map(|_| ())
}
#[track_caller]
fn pause(ms: u64) {
    crate::phase::sleep(Duration::from_millis(ms));
}
/// Switch to the Strategic Navy map mode.
pub(super) fn enter_navy_mode(process: &dyn Process, keys: &dyn GameInput) -> Result<()> {
    if !read(process, nui::navy_mode)? {
        super::mapmode::press_slot(process, keys, F2)?;
        wait(process, "strategic navy map mode", nui::navy_mode)?;
        pause(300);
    }
    Ok(())
}
/// Back to the default map mode.
pub(super) fn leave_navy_mode(process: &dyn Process, keys: &dyn GameInput) -> Result<()> {
    if read(process, nui::navy_mode)? && !super::ui::leave_strategic_modes(process, keys)? {
        return Err(Error::new(
            "input_readback_failed",
            "The Strategic Navy map mode stayed on after F2 and F1",
        ));
    }
    Ok(())
}
pub(super) fn close_region_view(process: &dyn Process, keys: &dyn GameInput) -> Result<()> {
    for attempt in 0..2 {
        if read(process, nui::region_view)?.is_none() {
            return Ok(());
        }
        // The view slides in; click its close button only where it rests.
        let (_, close) = settled(process, "region view", |r, i| {
            nui::region_view(r, i)?.ok_or_else(|| {
                Error::new("gui_geometry_unavailable", "Region view closed meanwhile")
            })
        })?;
        let (x, y) = close.center();
        click_at(keys, x, y)?;
        match wait(process, "region view closed", |r, i| {
            Ok(nui::region_view(r, i)?.is_none())
        }) {
            Ok(()) => return Ok(()),
            Err(error) if attempt == 1 => return Err(error),
            Err(_) => pause(300),
        }
    }
    Ok(())
}
/// Deselect every task force and close the fleet panel.
fn close_panel(process: &dyn Process, keys: &dyn GameInput) -> Result<()> {
    for _ in 0..8 {
        if !read(process, nui::panel_open)? {
            return Ok(());
        }
        let entries = read(process, nui::entries)?;
        if let Some(selected) = entries.iter().find(|e| e.selected) {
            click_at(
                keys,
                f64::from(selected.select.x) + 30.0,
                f64::from(selected.select.y + selected.select.h / 2),
            )?;
            pause(500);
            continue;
        }
        let close = settled(process, "fleet panel close", |r, i| {
            nui::header_rect(r, i, "btn_close")
        })?;
        let (x, y) = close.center();
        click_at(keys, x, y)?;
        let _ = wait(process, "fleet panel closed", |r, i| {
            Ok(!nui::panel_open(r, i)?)
        });
    }
    if read(process, nui::panel_open)? {
        return Err(Error::new("ui_blocked", "The fleet panel did not close"));
    }
    Ok(())
}
/// Leave the navy UI tidy (best effort; errors after the real work must not hide its result).
pub(super) fn release(process: &dyn Process, keys: &dyn GameInput) {
    let _ = close_region_view(process, keys);
    let _ = close_panel(process, keys);
    let _ = leave_navy_mode(process, keys);
}
pub(super) fn select_fleet(
    process: &dyn Process,
    keys: &dyn GameInput,
    name: &str,
    order: &[String],
) -> Result<()> {
    if read(process, nui::panel_fleet)?.is_some_and(|n| same_name(&n, name)) {
        return Ok(());
    }
    close_region_view(process, keys)?;
    let cards = settled(process, "fleet cards", nui::cards)?;
    let wanted_tfs: Vec<String> = own_fleets(process)
        .ok()
        .and_then(|fleets| {
            fleets
                .into_iter()
                .find(|f| same_name(&f.name, name))
                .map(|f| {
                    let mut names: Vec<String> = f
                        .task_forces
                        .iter()
                        .map(|t| t.name.to_lowercase())
                        .collect();
                    names.sort();
                    names
                })
        })
        .unwrap_or_default();
    let wanted = order
        .iter()
        .position(|n| same_name(n, name))
        .ok_or_else(|| Error::new("fleet_unknown", "The fleet is not among the own fleets"))?;
    // The card order is the fleet order; a different order is detected by the panel title and the
    // other cards are tried once each (a card click only selects, it changes nothing).
    let mut candidates: Vec<usize> = vec![wanted];
    candidates.extend((0..cards.len()).filter(|i| *i != wanted));
    for index in candidates {
        let Some(card) = cards.get(index) else {
            continue;
        };
        let x = f64::from(card.frame.x) + f64::from(card.frame.w) / 2.0;
        let y = (f64::from(card.frame.y) + f64::from(card.frame.h) / 2.0).min(1040.0);
        click_at(keys, x, y)?;
        // The title of a panel that was open before can still read for a moment after the
        // click (a stale 'Italy Fleet 1' made the right card look wrong, and the second click
        // on it closed the panel; live 6 Nov 2026): wait for the wanted title itself.
        // A half-written title read (invalid_string) counts as not yet.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        loop {
            // The title edit box does not always read (long names: invalid_string, live 6 Nov
            // 2026), so the panel also counts as the wanted fleet's when its object points at
            // that fleet.
            let by_title = read(process, |r, i| Ok(nui::panel_fleet(r, i).ok().flatten()))?
                .is_some_and(|n| same_name(&n, name));
            // The panel's task forces (read from the navies view's own list, reliable) equal
            // the wanted fleet's.
            let by_task_forces = !wanted_tfs.is_empty()
                && read(process, |r, i| Ok(nui::entries(r, i).ok()))
                    .ok()
                    .flatten()
                    .is_some_and(|shown| {
                        let mut names: Vec<String> =
                            shown.iter().map(|e| e.name.to_lowercase()).collect();
                        names.sort();
                        names == wanted_tfs
                    });
            if by_title || by_task_forces {
                pause(200);
                return Ok(());
            }
            if std::time::Instant::now() >= deadline {
                let panel = read(process, |r, i| Ok(nui::panel_fleet(r, i).ok().flatten()))
                    .ok()
                    .flatten();
                eprintln!("select_fleet5: want {name} card {index} title now {panel:?}");
                // builder 235: no fleet panel at all after a card click: the click reached the
                // map (the card bar is not drawn where memory places it; fx193a, 4 Dec 2026:
                // the Gulf of Guinea and Mozambique Channel panels opened). The other cards
                // would land on the map too: the sea panel is closed and the call stops.
                if panel.is_none() {
                    let _ = close_region_view(process, keys);
                    let _ = super::ui::close_state_view(process, keys);
                    return Err(Error::new(
                        "fleet_card_not_drawn",
                        format!("A click on {name}'s fleet card opened no fleet panel: the card bar is not drawn where the game's memory places it; no other card was clicked and nothing was changed"),
                    ));
                }
                break;
            }
            pause(60);
        }
    }
    Err(Error::new(
        "input_readback_failed",
        "No fleet card opened the wanted fleet panel",
    ))
}
/// The band the list shows its entries in: from the top of the first shown entry's select button to the bottom of
/// the last, inside `panel`; the panel's band when no entry is shown.
pub(super) fn list_band(entries: &[nui::Entry], panel: (i32, i32)) -> (i32, i32) {
    let shown = entries.iter().filter(|e| e.shown);
    let top = shown.clone().map(|e| e.select.y).min();
    let bottom = shown.map(|e| e.select.y + e.select.h).max();
    match (top, bottom) {
        (Some(t), Some(b)) if t < b => (t.max(panel.0), b.min(panel.1)),
        _ => panel,
    }
}
/// The wheel direction that brings an entry with no window into the list: rows move up (-1) when
/// it comes after the placed entries, down (+1) when before them; 0 when it has a window (its
/// position is known).
pub(super) fn search_sign(entries: &[nui::Entry], name: &str) -> i32 {
    let Some(at) = entries.iter().position(|e| same_name(&e.name, name)) else {
        return 0;
    };
    if entries[at].placed {
        return 0;
    }
    let first = entries.iter().position(|e| e.placed);
    match first {
        Some(f) if at < f => 1,
        _ => -1,
    }
}
/// Where the wheel turns the task force list: over its placed, shown entries (a list scrolls only
/// under the cursor) at the middle of its band; (200, 600) only when no entry is placed.
pub(super) fn list_wheel_point(entries: &[nui::Entry], band: (i32, i32)) -> (f64, f64) {
    entries
        .iter()
        .find(|e| e.placed && e.shown && e.select.w > 0)
        .map_or((200.0, 600.0), |e| {
            (
                f64::from(e.select.x) + f64::from(e.select.w) / 2.0,
                f64::from(band.0 + band.1) / 2.0,
            )
        })
}

/// The placed entries' layout: (name, top of the select button) of every entry a window stands
/// for.
fn entry_layout(entries: &[nui::Entry]) -> Vec<(String, i32)> {
    entries
        .iter()
        .filter(|e| e.placed)
        .map(|e| (e.name.trim().to_lowercase(), e.select.y))
        .collect()
}

/// BOUNDED SEARCH FOR A TASK FORCE NO WINDOW STANDS FOR (builder 284C). pr8a: hoi4_fleet_mission
/// 'hold -> training' for Hochseeflotte and I. U-Boots Flottille Weddigen hit the 60 s action
/// deadline 9 times (540 s): 55 wheel events and 865 waits for a movement that never came (the
/// glide's search waits 0.7 s for every event that moves nothing, 40 events a glide, and the
/// caller glided again up to 14 times). Here one wheel event at a time goes towards the entry's
/// side, at the list's own point ([`list_wheel_point`]), at most one event more than the rows
/// between it and the placed entries; an event that moves no placed entry ends the search at once
/// with what was seen (the list does not scroll under that point, or is at its end).
/// `read_after(before)` reads the entries once the list rests after an event; `send(sign)` sends
/// one wheel event.
pub(super) fn search_unplaced(
    name: &str,
    at: (f64, f64),
    entries: Vec<nui::Entry>,
    mut send: impl FnMut(i32) -> Result<()>,
    mut read_after: impl FnMut(&[(String, i32)]) -> Result<Vec<nui::Entry>>,
) -> Result<Vec<nui::Entry>> {
    let index = entries.iter().position(|e| same_name(&e.name, name));
    let placed: Vec<usize> = (0..entries.len()).filter(|i| entries[*i].placed).collect();
    let (Some(index), Some(first), Some(last)) = (index, placed.first(), placed.last()) else {
        return Err(Error::new(
            "gui_target_unavailable",
            format!("No window of the fleet panel's task force list is placed to scroll from ({name} not placed); nothing was changed"),
        ));
    };
    let sign = search_sign(&entries, name);
    let distance = if index < *first {
        first - index
    } else {
        index.saturating_sub(*last)
    };
    let bound = distance + 1;
    let names: Vec<String> = entries.iter().map(|e| e.name.trim().to_string()).collect();
    let mut entries = entries;
    for k in 1..=bound {
        let before = entry_layout(&entries);
        send(sign)?;
        let now = read_after(&before)?;
        if now.iter().any(|e| same_name(&e.name, name) && e.placed) {
            return Ok(now);
        }
        if entry_layout(&now) == before {
            return Err(Error::new(
                "gui_target_unavailable",
                format!(
                    "A wheel event at ({:.0}, {:.0}) moved no entry of the fleet panel's task force list (event {k} of at most {bound}, direction {sign}): {name} is entry {} of {} ({names:?}), windows stand for {:?}; nothing was changed. Live check: whether that list scrolls under this point at this resolution (the point is the placed entries' select button column, at the middle of the list band) and whether the panel shows more task forces than its rows",
                    at.0,
                    at.1,
                    index + 1,
                    names.len(),
                    before.iter().map(|(n, y)| format!("{n}@{y}")).collect::<Vec<_>>()
                ),
            ));
        }
        entries = now;
    }
    Err(Error::new(
        "gui_target_unavailable",
        format!(
            "{bound} wheel events at ({:.0}, {:.0}) (the rows between {name} and the placed entries, plus one) brought no window for it; windows stand for {:?}; nothing was changed",
            at.0,
            at.1,
            entry_layout(&entries)
        ),
    ))
}

pub(super) fn select_task_force(
    process: &dyn Process,
    keys: &dyn GameInput,
    name: &str,
) -> Result<()> {
    for _ in 0..14 {
        let entries = settled(process, "task force entries", nui::entries)?;
        // A selected task force is the only one shown; deselect it before selecting another.
        if let Some(other) = entries
            .iter()
            .find(|e| e.selected && !same_name(&e.name, name))
        {
            click_at(
                keys,
                f64::from(other.select.x) + 30.0,
                f64::from(other.select.y + other.select.h / 2),
            )?;
            pause(600);
            continue;
        }
        let Some(entry) = entries.iter().find(|e| same_name(&e.name, name)) else {
            return Err(Error::new(
                "task_force_unknown",
                "The task force is not shown in this fleet's panel",
            ));
        };
        if entry.selected {
            return Ok(());
        }
        // The list's view: where its shown entries lie (a hidden entry is outside it; live 129, g129a: the sixth task
        // force of a fleet was never selectable), within the panel's own band.
        let (top, bottom) = list_band(&entries, (250, 1000));
        let at = list_wheel_point(&entries, (top, bottom));
        if !entry.placed {
            let want = name.to_string();
            search_unplaced(
                &want,
                at,
                entries.clone(),
                |sign| keys.scroll_burst(GAME, at, sign * 240, 1),
                |before| {
                    // the movement starts within MOVE_START and rests when two reads agree
                    let started = std::time::Instant::now();
                    let mut last = read(process, nui::entries)?;
                    while entry_layout(&last) == before
                        && started.elapsed() < Duration::from_millis(700)
                    {
                        pause(40);
                        last = read(process, nui::entries)?;
                    }
                    let resting = std::time::Instant::now();
                    while resting.elapsed() < Duration::from_millis(1200) {
                        pause(40);
                        let now = read(process, nui::entries)?;
                        if entry_layout(&now) == entry_layout(&last) {
                            return Ok(now);
                        }
                        last = now;
                    }
                    Ok(last)
                },
            )?;
            pause(250);
            continue;
        }
        if !entry.shown || entry.select.y < top || entry.select.y + entry.select.h > bottom {
            // One glide brings the entry into the panel's list, then it is looked at afresh. An
            // entry no window stands for yet (a list recycling its windows) is searched for one
            // wheel event at a time towards its side of the placed entries.
            let want = name.to_string();
            super::glide::glide(
                process,
                keys,
                &super::glide::Glide {
                    at,
                    pixels: 240,
                    band: (f64::from(top), f64::from(bottom)),
                    search: search_sign(&entries, name),
                },
                || Ok(()),
                move |r, i| {
                    Ok(nui::entries(r, i)?
                        .iter()
                        .find(|e| same_name(&e.name, &want) && e.placed)
                        .map(|e| super::glide::span_y(&e.select)))
                },
            )?;
            pause(250);
            continue;
        }
        let click = (
            f64::from(entry.select.x) + 30.0,
            f64::from(entry.select.y + entry.select.h / 2),
        );
        click_at(keys, click.0, click.1)?;
        let want = name.to_string();
        wait(process, "task force selected", move |r, i| {
            Ok(nui::entries(r, i)?
                .iter()
                .any(|e| same_name(&e.name, &want) && e.selected))
        })
        .map_err(|e| {
            // what the live engineer needs to tell a missed click from a refused one (builder
            // 284C: pr8a 16 'task force selected: expected game change not observed', ~6.5 s each)
            let after = read(process, nui::entries).ok().map(|now| select_diagnosis(&now));
            Error::new(
                e.code,
                format!(
                    "{}; clicked ({:.0}, {:.0}) on {name}'s select button {:?}; entries after the click: {}",
                    e.message,
                    click.0,
                    click.1,
                    entry.select,
                    after.unwrap_or_else(|| "unread".to_string())
                ),
            )
        })?;
        pause(250);
        return Ok(());
    }
    Err(Error::new(
        "gui_target_unavailable",
        "The task force's select button could not be scrolled into view",
    ))
}

/// The entries as a failure note shows them: name, placed/shown, selected, select button.
fn select_diagnosis(entries: &[nui::Entry]) -> String {
    entries
        .iter()
        .map(|e| {
            format!(
                "{}[{}{}{}]@({},{} {}x{})",
                e.name.trim(),
                if e.placed { "p" } else { "-" },
                if e.shown { "s" } else { "-" },
                if e.selected { "S" } else { "-" },
                e.select.x,
                e.select.y,
                e.select.w,
                e.select.h
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Give the task force its mission with the game's mission button.
pub(super) fn set_mission(
    process: &dyn Process,
    keys: &dyn GameInput,
    plan: &MissionPlan,
) -> Result<Value> {
    clear_notices(process, keys)?;
    enter_navy_mode(process, keys)?;
    let result = (|| -> Result<Value> {
        close_region_view(process, keys)?;
        select_fleet(process, keys, &plan.fleet, &plan.order)?;
        select_task_force(process, keys, &plan.task_force)?;
        let (rect, state) = settled(process, "mission button", |r, i| {
            nui::bar_button(r, i, plan.button)
        })?;
        if state == 3 {
            return Err(Error::new(
                "mission_unavailable",
                format!(
                    "The game disables the {} mission button for this task force",
                    plan.mission
                ),
            ));
        }
        let (x, y) = rect.center();
        click_at(keys, x, y)?;
        let tf = plan.task_force.clone();
        let code = plan.code;
        wait(process, "mission set", move |r, i| {
            let (country, _) = economy::own_production(r, i)?;
            Ok(naval::fleets(r, i, country)?
                .iter()
                .flat_map(|f| f.task_forces.iter())
                .any(|t| same_name(&t.name, &tf) && t.mission_code == code))
        })
        .map_err(|_| {
            Error::new(
                "input_readback_failed",
                "The task force's mission did not change (the game may have refused it)",
            )
        })?;
        Ok(
            json!({"task_force":plan.task_force,"fleet":plan.fleet,"mission":plan.mission,"code":plan.code}),
        )
    })();
    release(process, keys);
    result
}

// ---- finding a sea region on screen ----------------------------------------------------------
/// Screen points to probe, nearest to the screen centre first, avoiding the panels, the top bar,
/// the fleet bar and the right-hand controls. Pure and deterministic.
pub(super) fn probe_points() -> Vec<(f64, f64)> {
    let mut points: Vec<(f64, f64)> = Vec::new();
    let mut y: f64 = 150.0;
    while y <= 880.0 {
        let mut x: f64 = 360.0;
        while x <= 1700.0 {
            let in_theatre = x > 1450.0 && y < 330.0;
            let in_mission_bar = (640.0..=1200.0).contains(&x) && y > 800.0;
            let in_controls = x > 1780.0;
            if !(in_theatre || in_mission_bar || in_controls) {
                points.push((x, y));
            }
            x += 170.0;
        }
        y += 130.0;
    }
    points.sort_by(|a, b| {
        let da = (a.0 - 960.0).powi(2) + (a.1 - 500.0).powi(2);
        let db = (b.0 - 960.0).powi(2) + (b.1 - 500.0).powi(2);
        da.partial_cmp(&db).unwrap()
    });
    points
}
pub(super) const PROBE_LIMIT: usize = 36;
/// Centre on `state` and left-click screen points until the region view names `region`.
/// Left clicks only open and close views: nothing is ordered here.
pub(super) fn find_region_point(
    process: &dyn Process,
    keys: &dyn GameInput,
    state: i32,
    region: &str,
) -> Result<((f64, f64), Vec<String>, String)> {
    close_panel(process, keys)?;
    close_region_view(process, keys)?;
    find_state(process, keys, state)?;
    let mut seen: Vec<String> = Vec::new();
    let mut canonical: Option<String> = None;
    // Direct first: the region's own sea provinces from the game's (or a mod's) map files,
    // projected on screen. A unique part of the name is enough ("Central Mediterranean").
    // The blind probe below took 48 s to give up on a near-miss name (live 6 Nov 2026).
    if let Some(dir) = process
        .identity()
        .and_then(|i| super::mapdata::game_dir(&i.exe).ok())
    {
        let names = super::airread::region_names(&dir);
        let picked = super::airact::pick_region(&names, region);
        if let (Err(e), false) = (&picked, names.is_empty()) {
            // Not a region of this game (or mod): say so at once instead of probing the map.
            return Err(Error::new("region_unknown", e.message.clone()));
        }
        if let Ok(id) = picked {
            let name_of = names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| region.to_string());
            canonical = Some(name_of.clone());
            let canonical = name_of;
            let positions = super::mapdata::positions(&dir)?;
            let provinces: Vec<i32> = super::mapdata::province_regions(&dir)?
                .iter()
                .filter(|(_, r)| **r == id)
                .map(|(p, _)| *p)
                .collect();
            let project_points = || {
                read(process, |r, i| {
                    let mut pts = Vec::new();
                    for p in &provinces {
                        if let Some(&(x, z)) = positions.get(p) {
                            if let Some(s) = super::screenmap::to_screen(r, i, x, z)? {
                                let in_theatre = s.0 > 1450.0 && s.1 < 330.0;
                                let in_mission_bar = (640.0..=1200.0).contains(&s.0) && s.1 > 800.0;
                                if (360.0..1700.0).contains(&s.0)
                                    && (150.0..880.0).contains(&s.1)
                                    && !in_theatre
                                    && !in_mission_bar
                                {
                                    pts.push(s);
                                }
                            }
                        }
                    }
                    Ok(pts)
                })
            };
            let mut points = project_points()?;
            if points.is_empty() {
                // None of the region's provinces on screen once the state is centred (pp2, 17 Nov
                // 2026: Lower Baltic Sea from Schleswig-Holstein saw only the Belts and the North
                // Sea): zoom out until its province nearest the screen centre shows, then project
                // again. Camera only; nothing is ordered.
                let near = read(process, |r, i| {
                    let mut best: Option<((f64, f64), f64)> = None;
                    for p in &provinces {
                        if let Some(&(x, z)) = positions.get(p) {
                            if let Some(s) = super::screenmap::to_screen(r, i, x, z)? {
                                let d = (s.0 - 960.0).powi(2) + (s.1 - 500.0).powi(2);
                                if best.is_none_or(|(_, b)| d < b) {
                                    best = Some(((x, z), d));
                                }
                            }
                        }
                    }
                    Ok(best.map(|(w, _)| w))
                })?;
                if let Some(at) = near {
                    super::screenmap::frame_two(
                        process,
                        keys,
                        at,
                        at,
                        (420.0, 160.0, 1650.0, 860.0),
                        || Ok(()),
                    )?;
                    points = project_points()?;
                }
            }
            points.sort_by(|a, b| {
                let d = |p: &(f64, f64)| (p.0 - 960.0).powi(2) + (p.1 - 500.0).powi(2);
                d(a).total_cmp(&d(b))
            });
            for (x, y) in points.into_iter().take(6) {
                click_at(keys, x, y)?;
                let mut found = None;
                for _ in 0..16 {
                    pause(70);
                    if let Some(view) = read(process, nui::region_view)? {
                        found = Some(view);
                        break;
                    }
                }
                match found {
                    Some((name, _)) => {
                        if !seen.iter().any(|s| same_name(s, &name)) {
                            seen.push(name.clone());
                        }
                        close_region_view(process, keys)?;
                        if same_name(&name, &canonical) || same_name(&name, region) {
                            return Ok(((x, y), seen, name));
                        }
                    }
                    None => super::ui::close_state_view(process, keys)?,
                }
            }
        }
    }
    for (x, y) in probe_points().into_iter().take(PROBE_LIMIT) {
        click_at(keys, x, y)?;
        // The view opens within a moment for a sea region; land opens the state view instead.
        let mut found = None;
        for _ in 0..16 {
            pause(70);
            if let Some(view) = read(process, nui::region_view)? {
                found = Some(view);
                break;
            }
        }
        match found {
            Some((name, _)) => {
                if !seen.iter().any(|s| same_name(s, &name)) {
                    seen.push(name.clone());
                }
                close_region_view(process, keys)?;
                if same_name(&name, region)
                    || canonical.as_deref().is_some_and(|c| same_name(&name, c))
                {
                    return Ok(((x, y), seen, name));
                }
            }
            None => {
                super::ui::close_state_view(process, keys)?;
            }
        }
    }
    Err(Error::new(
        "region_not_found",
        format!(
            "No sea region named {region:?} within reach of state {state}; regions seen: {}. Name a coastal state next to that sea",
            if seen.is_empty() { "none".to_string() } else { seen.join(" | ") }
        ),
    ))
}
/// Add `plan.region` to the fleet's area (or remove it) with a right click.
pub(super) fn region_op(
    process: &dyn Process,
    keys: &dyn GameInput,
    plan: &RegionPlan,
) -> Result<Value> {
    clear_notices(process, keys)?;
    enter_navy_mode(process, keys)?;
    let result = (|| -> Result<Value> {
        let ((x, y), seen, matched) = find_region_point(process, keys, plan.state, &plan.region)?;
        select_fleet(process, keys, &plan.fleet, &plan.order)?;
        if plan.remove {
            let (rect, state) = settled(process, "remove regions button", |r, i| {
                nui::bar_button(r, i, "btn_remove_regions")
            })?;
            if state == 3 {
                return Err(Error::new(
                    "mission_unavailable",
                    "The game disables the remove region button (the fleet has no region)",
                ));
            }
            let (bx, by) = rect.center();
            click_at(keys, bx, by)?;
            wait(process, "remove mode", |r, i| {
                Ok(nui::bar_button(r, i, "btn_remove_regions")?.1 == 2)
            })?;
        }
        keys.right_click(GAME, x, y)?;
        let fleet = plan.fleet.clone();
        let region = matched.clone();
        let remove = plan.remove;
        wait(process, "fleet area changed", move |r, i| {
            let (country, _) = economy::own_production(r, i)?;
            Ok(naval::fleets(r, i, country)?
                .iter()
                .find(|f| same_name(&f.name, &fleet))
                .is_some_and(|f| f.regions.iter().any(|(_, n)| same_name(n, &region)) != remove))
        })
        .map_err(|_| {
            Error::new(
                "input_readback_failed",
                "The fleet's area did not change (the game may have refused the region)",
            )
        })?;
        Ok(
            json!({"fleet":plan.fleet,"region":plan.region,"removed":plan.remove,"regions_seen_while_aiming":seen}),
        )
    })();
    release(process, keys);
    result
}

// ---- admirals --------------------------------------------------------------------------------
#[derive(Clone, Debug, PartialEq)]
pub(super) struct AdmiralPlan {
    pub fleet: String,
    /// None: unassign.
    pub admiral: Option<String>,
    pub order: Vec<String>,
}
pub(super) fn plan_admiral(
    fleets: &[Fleet],
    fleet: &str,
    admiral: Option<&str>,
) -> Result<AdmiralPlan> {
    let Some(f) = fleets.iter().find(|f| same_name(&f.name, fleet)) else {
        return Err(Error::new(
            "fleet_unknown",
            format!(
                "No own fleet named {fleet:?}; own fleets: {}",
                fleets
                    .iter()
                    .map(|f| f.name.trim())
                    .collect::<Vec<_>>()
                    .join(" | ")
            ),
        ));
    };
    if fleets.len() > 1
        && fleets.last().is_some_and(|l| std::ptr::eq(l, f))
        && f.task_forces.iter().all(|t| t.mission_code == 8)
    {
        return Err(Error::new(
            "reserve_fleet",
            "The reserve fleet has no admiral slot",
        ));
    }
    match (&f.admiral, admiral) {
        (Some(have), Some(want)) if same_name(have, want) => Err(Error::new(
            "nothing_to_change",
            format!("{} already leads fleet {:?}", have, f.name),
        )),
        (None, None) => Err(Error::new(
            "nothing_to_change",
            format!("Fleet {:?} has no admiral to unassign", f.name),
        )),
        _ => Ok(AdmiralPlan {
            fleet: f.name.clone(),
            admiral: admiral.map(|a| a.trim().to_string()),
            order: fleets.iter().map(|f| f.name.clone()).collect(),
        }),
    }
}
pub(super) fn admiral_now(process: &dyn Process, fleet: &str) -> Result<Option<Option<String>>> {
    Ok(own_fleets(process)?
        .iter()
        .find(|f| same_name(&f.name, fleet))
        .map(|f| f.admiral.clone()))
}
pub(super) fn settle_admiral(
    before: &Option<String>,
    now: Option<&Option<String>>,
    want: &Option<String>,
) -> super::settle::Verdict {
    use super::settle::Verdict;
    let eq = |a: &Option<String>, b: &Option<String>| match (a, b) {
        (Some(x), Some(y)) => same_name(x, y),
        (None, None) => true,
        _ => false,
    };
    match now {
        Some(n) if eq(n, want) => Verdict::Reached,
        Some(n) if eq(n, before) => Verdict::Unchanged,
        Some(_) => Verdict::Diverged,
        None => Verdict::Unknown,
    }
}
/// Open the fleet panel's commander list and read it (nothing is assigned).
fn open_leader_list(process: &dyn Process, keys: &dyn GameInput) -> Result<()> {
    // The portrait slot of the header ("Click to assign.") is the frame of the portrait.
    let frame = settled(process, "commander slot", |r, i| {
        let header = nui::header(r, i)?
            .ok_or_else(|| Error::new("gui_target_unavailable", "Fleet panel is not open"))?;
        crate::gui_tree::rect(
            r,
            i,
            nui::child_of(r, i, header, "naval_unit_leader_frame")?,
            GAME,
        )
    })?;
    let (x, y) = frame.center();
    click_at(keys, x, y)?;
    wait(process, "commander list open", nui::leader_open)?;
    pause(400);
    Ok(())
}
fn close_leader_list(process: &dyn Process, keys: &dyn GameInput) {
    if read(process, |r, i| Ok(nui::leader_open(r, i).unwrap_or(false))).unwrap_or(false) {
        if let Ok(rect) = settled(process, "commander close", |r, i| {
            nui::leader_button(r, i, "close_button")
        }) {
            let (x, y) = rect.center();
            let _ = click_at(keys, x, y);
            let _ = wait(process, "commander list closed", |r, i| {
                Ok(!nui::leader_open(r, i)?)
            });
        }
    }
}
/// Names and skills of the admirals the list offers for this fleet (assigns nothing).
pub(super) fn list_admirals(
    process: &dyn Process,
    keys: &dyn GameInput,
    fleet: &str,
    order: &[String],
) -> Result<Vec<nui::Admiral>> {
    clear_notices(process, keys)?;
    enter_navy_mode(process, keys)?;
    let result = (|| -> Result<Vec<nui::Admiral>> {
        close_region_view(process, keys)?;
        select_fleet(process, keys, fleet, order)?;
        open_leader_list(process, keys)?;
        let rows = settled(process, "admiral list", nui::leader_rows)?;
        close_leader_list(process, keys);
        Ok(rows)
    })();
    close_leader_list(process, keys);
    release(process, keys);
    result
}
/// Put `plan.admiral` in command of the fleet (or unassign) from the fleet panel's list.
pub(super) fn assign_admiral(
    process: &dyn Process,
    keys: &dyn GameInput,
    plan: &AdmiralPlan,
) -> Result<Value> {
    clear_notices(process, keys)?;
    enter_navy_mode(process, keys)?;
    let result = (|| -> Result<Value> {
        close_region_view(process, keys)?;
        select_fleet(process, keys, &plan.fleet, &plan.order)?;
        open_leader_list(process, keys)?;
        let Some(wanted) = plan.admiral.as_deref() else {
            let rect = settled(process, "unassign", |r, i| {
                nui::leader_button(r, i, "no_leader_button")
            })?;
            let (x, y) = rect.center();
            click_at(keys, x, y)?;
            super::ui::accept_command(process, keys)?;
            let fleet = plan.fleet.clone();
            wait(process, "admiral unassigned", move |r, i| {
                let (country, _) = economy::own_production(r, i)?;
                Ok(naval::fleets(r, i, country)?
                    .iter()
                    .any(|f| same_name(&f.name, &fleet) && f.admiral.is_none()))
            })?;
            return Ok(json!({"fleet":plan.fleet,"admiral":null}));
        };
        let find = |r: &Reader<'_>, i: u64| -> Result<Option<nui::Admiral>> {
            Ok(nui::leader_rows(r, i)?
                .into_iter()
                .find(|a| same_name(&a.name, wanted)))
        };
        let Some(_) = settled(process, "admiral list", find)? else {
            let names: Vec<String> = read(process, nui::leader_rows)?
                .into_iter()
                .map(|a| a.name)
                .collect();
            return Err(Error::new(
                "unknown_commander",
                format!("No such admiral in the list. Listed: {}", names.join(", ")),
            ));
        };
        let band = read(process, nui::leader_band)?;
        // The drawn portrait (the row's lower part) glides into the list band in one movement.
        let outcome = super::glide::glide(
            process,
            keys,
            &super::glide::Glide {
                at: (960.0, 560.0),
                pixels: 240,
                band: (f64::from(band.0), f64::from(band.1)),
                search: 0,
            },
            || {
                if read(process, |r, i| Ok(nui::leader_open(r, i).unwrap_or(false)))? {
                    Ok(())
                } else {
                    Err(Error::new("input_readback_failed", "Commander list closed"))
                }
            },
            |r, i| {
                Ok(find(r, i)?.map(|a| {
                    let bottom = f64::from(a.icon.y + a.icon.h);
                    (bottom - f64::from(nui::PORTRAIT_DRAWN), bottom)
                }))
            },
        )?;
        if outcome == super::glide::Glided::Unknown {
            return Err(Error::new(
                "gui_target_unavailable",
                "The admiral left the list",
            ));
        }
        let row = settled(process, "admiral row", |r, i| {
            find(r, i)?
                .ok_or_else(|| Error::new("gui_target_unavailable", "The admiral left the list"))
        })?;
        let bottom = row.icon.y + row.icon.h;
        if bottom - nui::PORTRAIT_DRAWN < band.0 || bottom > band.1 {
            return Err(Error::new(
                "gui_target_unavailable",
                format!("Admiral row not in view: {:?}", row.icon),
            ));
        }
        click_at(
            keys,
            f64::from(row.icon.x) + 34.0,
            f64::from(bottom - nui::PORTRAIT_DRAWN / 2),
        )?;
        // Moving an admiral who leads another fleet asks for confirmation.
        super::ui::accept_command(process, keys)?;
        let fleet = plan.fleet.clone();
        let want = wanted.to_string();
        wait(process, "admiral assigned", move |r, i| {
            let (country, _) = economy::own_production(r, i)?;
            Ok(naval::fleets(r, i, country)?.iter().any(|f| {
                same_name(&f.name, &fleet)
                    && f.admiral.as_deref().is_some_and(|a| same_name(a, &want))
            }))
        })?;
        Ok(json!({"fleet":plan.fleet,"admiral":wanted}))
    })();
    close_leader_list(process, keys);
    release(process, keys);
    result
}

/// `hoi4_naval_production_options`: the ship and convoy designs the Production panel can build
/// (not decommissioned) and the own naval lines. Memory only.
pub(super) fn production_options(process: &dyn Process) -> Result<Value> {
    let all = super::designs::read_all(process)?;
    let lines = super::production::lines(process)?;
    let buildable: Vec<Value> = all
        .iter()
        .filter(|d| super::designs::kind_of(&d.variant.type_key) == "ship" && !d.variant.obsolete)
        .map(|d| {
            json!({"design_id":d.variant.id,"name":d.variant.name,"class_suffix":d.variant.class_suffix,
                "equipment":d.variant.type_key,"convoy":super::naval::is_convoy_key(&d.variant.type_key),
                "manpower":d.variant.manpower,
                "lines":d.lines.iter().map(|(h, n)| json!({"line_handle":h,"requested_factories":n})).collect::<Vec<_>>()})
        })
        .collect();
    let naval_lines: Vec<Value> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.naval)
        .map(|(i, l)| json!({"line_index":i,"line_handle":l.handle,"equipment":l.key,
            "convoy":l.key.as_deref().is_some_and(super::naval::is_convoy_key),"requested_factories":l.requested}))
        .collect();
    Ok(json!({"designs":buildable,"naval_lines":naval_lines,
        "how":"hoi4_production_add {equipment: <the design's equipment key, e.g. ship_hull_light_2 or convoy_1>, design?: <design_id>, factories}; hoi4_production_set {line: <line_index>, equipment, factories}; hoi4_design_create makes new ship variants",
        "note":"The game's naval factories are the dockyards (hoi4_economy factory_trigger_count.naval); a ship line's factories are dockyards. Whether the game offers a design depends on its technology; designs the game flags invalid (no battery/core module) are not listed as buildable by the Production panel."}))
}

// ---- new fleet -------------------------------------------------------------------------------
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CreatePlan {
    pub task_force: String,
    pub from_fleet: String,
    pub fleets_before: usize,
    pub order: Vec<String>,
}
pub(super) fn plan_create(fleets: &[Fleet], task_force: &str) -> Result<CreatePlan> {
    let (index, fleet, tf) = find_task_force(fleets, task_force)?;
    if fleets.len() > 1 && index + 1 == fleets.len() && tf.mission_code == 8 {
        return Err(Error::new(
            "reserve_fleet",
            "A reserve task force cannot found a fleet; it holds unassigned ships",
        ));
    }
    if fleet.task_forces.len() < 2 {
        return Err(Error::new(
            "nothing_to_change",
            format!(
                "{} is already alone in fleet {:?}",
                tf.name,
                fleet.name.trim()
            ),
        ));
    }
    if fleets.len() >= 40 {
        return Err(Error::new(
            "too_many_fleets",
            "The game's fleet bar holds too many fleets already",
        ));
    }
    Ok(CreatePlan {
        task_force: tf.name.clone(),
        from_fleet: fleet.name.clone(),
        fleets_before: fleets.len(),
        order: fleets.iter().map(|f| f.name.clone()).collect(),
    })
}
/// A new fleet holds exactly the named task force, the old fleet lost it, the fleet count grew by one.
pub(super) fn settle_create(fleets: &[Fleet], plan: &CreatePlan) -> super::settle::Verdict {
    use super::settle::Verdict;
    let holder = fleets.iter().find(|f| {
        f.task_forces
            .iter()
            .any(|t| same_name(&t.name, &plan.task_force))
    });
    match holder {
        Some(h)
            if !same_name(&h.name, &plan.from_fleet)
                && h.task_forces.len() == 1
                && fleets.len() == plan.fleets_before + 1 =>
        {
            Verdict::Reached
        }
        Some(h) if same_name(&h.name, &plan.from_fleet) && fleets.len() == plan.fleets_before => {
            Verdict::Unchanged
        }
        Some(_) => Verdict::Diverged,
        None => Verdict::Unknown,
    }
}
/// Select the task force, then the bottom bar's "+" card founds a new fleet from it.
pub(super) fn create_fleet(
    process: &dyn Process,
    keys: &dyn GameInput,
    plan: &CreatePlan,
) -> Result<Value> {
    clear_notices(process, keys)?;
    enter_navy_mode(process, keys)?;
    let result = (|| -> Result<Value> {
        close_region_view(process, keys)?;
        select_fleet(process, keys, &plan.from_fleet, &plan.order)?;
        select_task_force(process, keys, &plan.task_force)?;
        let (rect, state) = settled(process, "new fleet card", nui::new_fleet_card)?;
        if state == 3 {
            return Err(Error::new(
                "mission_unavailable",
                "The game disables the new fleet card",
            ));
        }
        let (x, y) = rect.center();
        click_at(keys, x, y)?;
        let before = plan.fleets_before;
        let tf = plan.task_force.clone();
        let from = plan.from_fleet.clone();
        wait(process, "new fleet", move |r, i| {
            let (country, _) = economy::own_production(r, i)?;
            let fleets = naval::fleets(r, i, country)?;
            Ok(fleets.len() == before + 1
                && fleets.iter().any(|f| {
                    !same_name(&f.name, &from)
                        && f.task_forces.len() == 1
                        && same_name(&f.task_forces[0].name, &tf)
                }))
        })?;
        let now = own_fleets(process)?;
        let name = now
            .iter()
            .find(|f| {
                f.task_forces
                    .iter()
                    .any(|t| same_name(&t.name, &plan.task_force))
            })
            .map(|f| f.name.trim().to_string());
        Ok(
            json!({"task_force":plan.task_force,"new_fleet":name,"from_fleet":plan.from_fleet.trim()}),
        )
    })();
    release(process, keys);
    result
}

#[cfg(test)]
mod tests {
    use super::super::naval::{Fleet, TaskForce};
    use super::super::settle::Verdict;
    use super::*;
    #[test]
    fn a_task_force_outside_the_list_view_is_mapped_and_scrolled_to() {
        // g129a: six task forces, the list shows five rows: the sixth window is hidden, not missing
        let rows = nui::entry_rows(
            &[1, 2, 3, 4, 5, 6],
            &[true, true, true, true, true, false],
            6,
        )
        .unwrap();
        assert_eq!(rows[5], (6, false));
        assert!(rows[..5].iter().all(|r| r.1));
        // spare hidden windows beyond the task forces: the shown ones only
        let rows = nui::entry_rows(&[1, 2, 3, 4], &[true, false, true, false], 2).unwrap();
        assert_eq!(rows, vec![(1, true), (3, true)]);
        assert!(nui::entry_rows(&[1, 2, 3], &[true, false, false], 2).is_none());
        let e = |y: i32, shown: bool| nui::Entry {
            name: String::new(),
            select: crate::gui_tree::Rect {
                x: 10,
                y,
                w: 60,
                h: 30,
            },
            selected: false,
            y,
            shown,
            placed: true,
        };
        let list = [e(300, true), e(400, true), e(500, true), e(600, false)];
        assert_eq!(list_band(&list, (250, 1000)), (300, 530));
        assert_eq!(list_band(&[e(600, false)], (250, 1000)), (250, 1000));
        assert_eq!(
            list_band(&[e(200, true), e(990, true)], (250, 1000)),
            (250, 1000)
        );
    }
    #[test]
    fn pr8a_replayed_an_unplaced_task_force_search_is_bounded_and_fails_fast_with_what_it_saw() {
        // pr8a: 'Hochseeflotte (Kriegsmarine) hold -> training' hit the 60 s deadline 6 times,
        // each with 55 wheel events and 865 waits for a movement (the list never moved)
        let names = [
            "Ostseeflotte",
            "Marineschule Kiel",
            "Aufklärungsstreitkräfte",
            "Panzerschiffe",
            "Zerstörer",
            "Torpedoboote",
            "Hochseeflotte",
        ];
        let rows = |offset: usize| -> Vec<nui::Entry> {
            names
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    let row = i as i32 - offset as i32;
                    let placed = (0..5).contains(&row);
                    nui::Entry {
                        name: n.to_string(),
                        select: crate::gui_tree::Rect {
                            x: if placed { 40 } else { 0 },
                            y: if placed { 320 + 60 * row } else { 0 },
                            w: if placed { 60 } else { 0 },
                            h: if placed { 30 } else { 0 },
                        },
                        selected: false,
                        y: 0,
                        shown: placed,
                        placed,
                    }
                })
                .collect()
        };
        let start = rows(0);
        let band = list_band(&start, (250, 1000));
        let at = list_wheel_point(&start, band);
        assert_eq!(at, (70.0, f64::from(band.0 + band.1) / 2.0));
        // the list does not move under the wheel: one event, then the real reason
        let mut sent = 0;
        let err = search_unplaced(
            "Hochseeflotte",
            at,
            start.clone(),
            |_| {
                sent += 1;
                Ok(())
            },
            |_| Ok(rows(0)),
        )
        .unwrap_err();
        assert_eq!(sent, 1);
        assert_eq!(err.code, "gui_target_unavailable");
        assert!(
            err.message.contains("moved no entry") && err.message.contains("entry 7 of 7"),
            "{}",
            err.message
        );
        // a list that scrolls one row an event: two rows away, found in two events
        let mut offset = 0;
        let mut signs = Vec::new();
        let found = search_unplaced(
            "Hochseeflotte",
            at,
            start.clone(),
            |sign| {
                signs.push(sign);
                Ok(())
            },
            |_| {
                offset += 1;
                Ok(rows(offset))
            },
        )
        .unwrap();
        assert_eq!(signs, vec![-1, -1]);
        assert!(found.iter().any(|e| e.name == "Hochseeflotte" && e.placed));
        // a list that moves but never brings it: at most the rows between plus one event
        let mut sent = 0;
        let mut flip = false;
        let err = search_unplaced(
            "Hochseeflotte",
            at,
            start,
            |_| {
                sent += 1;
                Ok(())
            },
            |_| {
                flip = !flip;
                Ok(rows(usize::from(flip)))
            },
        )
        .unwrap_err();
        assert_eq!(sent, 3);
        assert!(err.message.contains("brought no window"), "{}", err.message);
    }
    #[test]
    fn task_force_rows_are_matched_by_the_names_their_windows_show() {
        let tfs: Vec<String> = (1..=6).map(|k| format!("Reserve fleet {k}")).collect();
        let named = |ks: &[usize]| -> Vec<Option<String>> {
            ks.iter()
                .map(|k| (*k > 0).then(|| format!("reserve fleet {k}")))
                .collect()
        };
        // a pool longer than the list: eight windows, five shown, the sixth hidden, two spares
        // still naming a fleet opened before
        let windows = [10, 11, 12, 13, 14, 15, 16, 17];
        let shown = [true, true, true, true, true, false, false, false];
        let names = named(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let rows = nui::match_rows(&tfs, &windows, &shown, &names).unwrap();
        assert_eq!(rows[5], Some((15, false)));
        assert!(rows[..5].iter().all(|r| r.is_some_and(|r| r.1)));
        // a recycled list: five windows scrolled one row down show 2..6, the first has none
        let rows = nui::match_rows(
            &tfs,
            &[20, 21, 22, 23, 24],
            &[true; 5],
            &named(&[2, 3, 4, 5, 6]),
        )
        .unwrap();
        assert_eq!(rows[0], None);
        assert_eq!(rows[5], Some((24, true)));
        // windows in another order
        let rows = nui::match_rows(&tfs[..2], &[30, 31], &[true, true], &named(&[2, 1])).unwrap();
        assert_eq!(rows, vec![Some((31, true)), Some((30, true))]);
        // a shown window naming no task force of this fleet: the index rules decide
        assert!(nui::match_rows(&tfs[..2], &[1, 2, 3], &[true; 3], &named(&[1, 2, 9])).is_none());
        // no names: the pool rule (no window past the task forces shown)
        let rows = nui::match_rows(
            &tfs,
            &windows,
            &shown,
            &[None, None, None, None, None, None, None, None],
        )
        .unwrap();
        assert_eq!(rows[5], Some((15, false)));
        // the search direction for an entry with no window
        let e = |n: &str, placed: bool| nui::Entry {
            name: n.into(),
            select: crate::gui_tree::Rect {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            },
            selected: false,
            y: 0,
            shown: placed,
            placed,
        };
        let list = [e("a", false), e("b", true), e("c", true), e("d", false)];
        assert_eq!(search_sign(&list, "a"), 1);
        assert_eq!(search_sign(&list, "d"), -1);
        assert_eq!(search_sign(&list, "b"), 0);
    }
    #[test]
    fn a_fleet_title_cut_at_31_characters_matches_its_full_name_only() {
        assert!(same_name(
            "Comando Navale Ionio e Basso Ad",
            "Comando Navale Ionio e Basso Adriatico"
        ));
        assert!(same_name(
            "comando navale sicilia",
            "Comando Navale Sicilia"
        ));
        // short names never match by prefix
        assert!(!same_name("Comando Navale", "Comando Navale Sicilia"));
        assert!(!same_name(
            "Comando Navale Ionio e Basso Ad",
            "Comando Navale Ionio e Basso Tirreno"
        ));
    }

    fn tf(name: &str, code: i32) -> TaskForce {
        TaskForce {
            name: name.into(),
            place: None,
            mission_code: code,
            ships: Vec::new(),
        }
    }
    fn fleets() -> Vec<Fleet> {
        vec![
            Fleet {
                name: "Kriegsmarine".into(),
                home_port: None,
                admiral: None,
                regions: vec![("STRATEGICREGION_173".into(), "Eastern North Sea".into())],
                task_forces: vec![tf("Hochseeflotte", 0), tf("Ostseeflotte", 1)],
            },
            Fleet {
                name: "U-Flotte ".into(),
                home_port: None,
                admiral: None,
                regions: Vec::new(),
                task_forces: vec![tf("I. U-Boots", 0)],
            },
            Fleet {
                name: "Reserve".into(),
                home_port: None,
                admiral: None,
                regions: Vec::new(),
                task_forces: vec![tf("Reserve fleet 1", 8)],
            },
        ]
    }
    #[test]
    fn mission_plans_refuse_before_input() {
        let f = fleets();
        let p = plan_mission(&f, "hochseeflotte", "strike_force").unwrap();
        assert_eq!((p.code, p.button, p.before_code), (2, "btn_mission2", 0));
        assert_eq!(p.order[1].trim(), "U-Flotte");
        assert_eq!(
            plan_mission(&f, "Nope", "patrol").unwrap_err().code,
            "task_force_unknown"
        );
        assert_eq!(
            plan_mission(&f, "Hochseeflotte", "ram").unwrap_err().code,
            "invalid_arguments"
        );
        assert_eq!(
            plan_mission(&f, "Ostseeflotte", "patrol").unwrap_err().code,
            "nothing_to_change"
        );
        assert_eq!(
            plan_mission(&f, "Hochseeflotte", "hold").unwrap_err().code,
            "nothing_to_change"
        );
        assert_eq!(
            plan_mission(&f, "I. U-Boots", "convoy_raiding")
                .unwrap_err()
                .code,
            "no_assigned_region"
        );
        assert_eq!(
            plan_mission(&f, "Reserve fleet 1", "patrol")
                .unwrap_err()
                .code,
            "reserve_fleet"
        );
        // Hold needs no area and works for a task force that has a mission.
        assert_eq!(plan_mission(&f, "Ostseeflotte", "hold").unwrap().code, 0);
    }
    #[test]
    fn create_plans_and_settlement() {
        let f = fleets();
        let p = plan_create(&f, "Ostseeflotte").unwrap();
        assert_eq!(
            (p.fleets_before, p.from_fleet.as_str()),
            (3, "Kriegsmarine")
        );
        assert_eq!(
            plan_create(&f, "I. U-Boots").unwrap_err().code,
            "nothing_to_change"
        );
        assert_eq!(
            plan_create(&f, "Reserve fleet 1").unwrap_err().code,
            "reserve_fleet"
        );
        assert_eq!(
            plan_create(&f, "Nope").unwrap_err().code,
            "task_force_unknown"
        );
        let mut after = fleets();
        let moved = after[0].task_forces.remove(1);
        after.push(Fleet {
            name: "Flotta 2".into(),
            home_port: None,
            admiral: None,
            regions: Vec::new(),
            task_forces: vec![moved],
        });
        assert_eq!(settle_create(&after, &p), Verdict::Reached);
        assert_eq!(settle_create(&f, &p), Verdict::Unchanged);
    }
    #[test]
    fn region_plans() {
        let f = fleets();
        let p = plan_region(&f, "kriegsmarine", "Danish Belts", 58, false).unwrap();
        assert_eq!((p.state, p.remove), (58, false));
        assert_eq!(
            plan_region(&f, "Kriegsmarine", "eastern north sea", 56, false)
                .unwrap_err()
                .code,
            "already_assigned"
        );
        assert_eq!(
            plan_region(&f, "Kriegsmarine", "Danish Belts", 58, true)
                .unwrap_err()
                .code,
            "region_not_assigned"
        );
        assert!(
            plan_region(&f, "Kriegsmarine", "Eastern North Sea", 56, true)
                .unwrap()
                .remove
        );
        assert_eq!(
            plan_region(&f, "U-Flotte", "X", 1, false).unwrap().fleet,
            "U-Flotte "
        );
        assert_eq!(
            plan_region(&f, "Nope", "X", 1, false).unwrap_err().code,
            "fleet_unknown"
        );
        assert_eq!(
            plan_region(&f, "Reserve", "X", 1, false).unwrap_err().code,
            "reserve_fleet"
        );
    }
    #[test]
    fn settlement_compares_only_the_ordered_field() {
        assert_eq!(settle_mission(0, Some(1), 1), Verdict::Reached);
        assert_eq!(settle_mission(0, Some(0), 1), Verdict::Unchanged);
        assert_eq!(settle_mission(0, Some(2), 1), Verdict::Diverged);
        assert_eq!(settle_mission(0, None, 1), Verdict::Unknown);
        assert_eq!(settle_region(false, Some(true), true), Verdict::Reached);
        assert_eq!(settle_region(false, Some(false), true), Verdict::Unchanged);
        assert_eq!(settle_region(true, Some(false), false), Verdict::Reached);
        assert_eq!(settle_region(true, Some(true), false), Verdict::Unchanged);
        assert_eq!(settle_region(true, None, false), Verdict::Unknown);
    }
    #[test]
    fn probe_points_avoid_panels_and_start_near_the_centre() {
        let points = probe_points();
        assert!(points.len() > PROBE_LIMIT);
        let first = points[0];
        assert!((first.0 - 960.0).abs() < 200.0 && (first.1 - 500.0).abs() < 200.0);
        assert!(points
            .iter()
            .all(|p| p.0 >= 360.0 && p.0 <= 1780.0 && p.1 >= 150.0 && p.1 <= 880.0));
        assert!(!points.iter().any(|p| p.0 > 1450.0 && p.1 < 330.0));
        assert!(!points
            .iter()
            .any(|p| (640.0..=1200.0).contains(&p.0) && p.1 > 800.0));
    }
}
