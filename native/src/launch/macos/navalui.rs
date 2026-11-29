//! Naval UI reads on macOS (1.19.4.1, DFA875A5): the Strategic Navy map mode (F2), the fleet cards of the
//! bottom bar, the fleet panel (`CNaviesView`) with its task force entries, the mission bar and
//! the leader window. Memory reads only; every rectangle comes from the laid-out sprites and is
//! a click target, never an authorization.
//!
//! Mapped live on 26 October 2026 (Germany, 15 October 1938, 1920x1080):
//! * interface manager slot +0x1c8 `CFleetsBottomBar`: window `navy_leader_window` +0x850, its
//!   `centering_box` holds `new_fleet_window` (the "+" card) and `fleets_box` (one card per fleet,
//!   the reserve fleet last); slot +0x1e0 `CNaviesView`: `naviesview_window` +0x6c70 (fleet panel;
//!   grid `detailed_fleet_box` holds the fleet header), `action_bar_window` +0x6c80 (missions),
//!   `target_bar_window` +0x6c88, `tool_bar_window` +0x6e40; the displayed task force entries are
//!   the Clausewitz array at view +0x30 (`CTaskForceViewEntry`, whose window pointer is entry
//!   +0x2390).
//!
//! 1.19.4.1 (31 October 2026, located by RTTI class of each pointer): `CNaviesView` grew, so the
//! leader window moved +0x4218 -> +0x4ca8 and the panel windows +0xe90 (+0x7b00/+0x7b10/+0x7b18,
//! toolbar +0x7cd0, task forces +0x7cb8); the bottom bar root moved +0x850 -> +0x910 and window
//! roots +0x4b8 -> +0x518. Entry window +0x2390 and task force name +0x258 await an open panel.
use super::ui::read;
use crate::{
    error::{Error, Result},
    game,
    gui_tree::{self, Rect},
    memory::Reader,
    platform::Process,
    xlayout::{self, fld, img},
};
use serde_json::{json, Map, Value};

pub(super) const GAME: (u32, u32) = (1920, 1080);
const MANAGER: u64 = 0x670;
pub(super) const SLOT_BOTTOM: u64 = 0x1c8;
pub(super) const SLOT_NAVIES: u64 = 0x1e0;
const BOTTOM_ROOT: u64 = 0x910;
const NV_WINDOW: u64 = 0x7b00;
const NV_ACTION: u64 = 0x7b10;
/// `CNavyLeaderWindow` member of the fleet view and its root window `navyleaderwindow`.
const NV_LEADER_WINDOW: u64 = 0x4ca8;
const LEADER_ROOT: u64 = 0x518;
const NV_TARGET: u64 = 0x7b18;
const NV_TOOLBAR: u64 = 0x7cd0;
const NV_ENTRIES: u64 = 0x30;
const ENTRY_WINDOW: u64 = 0x26f0;
/// Task forces the panel shows now (`CTaskForce`, name at +0x258): all of the fleet's while none is
/// selected, only the selected one afterwards. The shown entry windows are re-bound to them in the
/// same order (selecting the second task force showed it in the first window, 26 October 2026).
const NV_TASK_FORCES: u64 = 0x7cb8;
const TF_NAME: u64 = 0x258;

const GRID_ITEMS: u64 = 0x190;
const ITEM_CONTAINER: u64 = 0x10;
const TEXT: u64 = 0x100;
const BUTTON_TEXT: u64 = 0x160;
/// Owners of the fields above (macOS 1.19.4.1 RTTI names and vtables; 0 when no
/// vtable is reviewed).
const IDLER: xlayout::Class = xlayout::Class::new("CInGameIdler", 0x35089d8);
const MANAGER_CLASS: xlayout::Class = xlayout::Class::new("idler.manager", 0);
const BOTTOM_BAR: xlayout::Class = xlayout::Class::new("CFleetsBottomBar", 0);
const NAVIES_VIEW: xlayout::Class = xlayout::Class::new("CNaviesView", 0);
const LEADER_WINDOW: xlayout::Class = xlayout::Class::new("CNavyLeaderWindow", 0);
const ENTRY: xlayout::Class = xlayout::Class::new("CTaskForceViewEntry", 0);
const TASK_FORCE: xlayout::Class = xlayout::Class::new("CTaskForce", 0x351f208);
const REGION_VIEW: xlayout::Class = xlayout::Class::new("CCountryNavalRegionView", 0);
const EDIT_BOX: xlayout::Class = xlayout::Class::new("CEditBox", 0x36bc6a0);
const SHOWN: xlayout::Class = xlayout::Class::new("CInstantTextObject", SHOWN_VTABLE);
const GRID: xlayout::Class = xlayout::Class::new("CStandardGridBox", 0x36cca80);
const GRID_ITEM: xlayout::Class = xlayout::Class::new("grid.item", 0);
const TEXT_BOX: xlayout::Class = xlayout::Class::new("gui.text", 0);
const BUTTON: xlayout::Class = xlayout::Class::new("gui.button", 0);
const CONTAINER: xlayout::Class = xlayout::Class::new("CContainerWindow", 0x36ba978);
/// Field of a view in the interface manager slot `slot`.
fn view_class(slot: u64) -> xlayout::Class {
    match slot {
        SLOT_BOTTOM => BOTTOM_BAR,
        SLOT_NAVIES => NAVIES_VIEW,
        REGION_VIEW_SLOT => REGION_VIEW,
        _ => xlayout::Class::new("idler.manager.view", 0),
    }
}
pub(super) fn item_window(r: &Reader<'_>, item: u64) -> Result<u64> {
    r.u64(item + fld(r.string_abi(), &GRID_ITEM, ITEM_CONTAINER)?)
}
pub(super) fn view(r: &Reader<'_>, image: u64, slot: u64) -> Result<u64> {
    let abi = r.string_abi();
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let manager = r.u64(idler + fld(abi, &IDLER, MANAGER)?)?;
    let view = r.u64(manager + fld(abi, &MANAGER_CLASS, slot)?)?;
    if view == 0 {
        return Err(Error::new("invalid_gui", "Naval view unavailable"));
    }
    Ok(view)
}
fn root_at(
    r: &Reader<'_>,
    image: u64,
    view: u64,
    class: &xlayout::Class,
    field: u64,
) -> Result<u64> {
    gui_tree::container(r, r.u64(view + fld(r.string_abi(), class, field)?)?, image)?
        .ok_or_else(|| Error::new("invalid_gui", "Naval window unavailable"))
}
/// Named windows of the fleet panel view.
pub(super) fn panel(r: &Reader<'_>, image: u64) -> Result<u64> {
    root_at(
        r,
        image,
        view(r, image, SLOT_NAVIES)?,
        &NAVIES_VIEW,
        NV_WINDOW,
    )
}
pub(super) fn leader_root(r: &Reader<'_>, image: u64) -> Result<u64> {
    let abi = r.string_abi();
    let window = r.u64(view(r, image, SLOT_NAVIES)? + fld(abi, &NAVIES_VIEW, NV_LEADER_WINDOW)?)?;
    gui_tree::container(
        r,
        r.u64(window + fld(abi, &LEADER_WINDOW, LEADER_ROOT)?)?,
        image,
    )?
    .ok_or_else(|| Error::new("invalid_gui", "Navy leader window unavailable"))
}
pub(super) fn action_bar(r: &Reader<'_>, image: u64) -> Result<u64> {
    root_at(
        r,
        image,
        view(r, image, SLOT_NAVIES)?,
        &NAVIES_VIEW,
        NV_ACTION,
    )
}
pub(super) fn target_bar(r: &Reader<'_>, image: u64) -> Result<u64> {
    root_at(
        r,
        image,
        view(r, image, SLOT_NAVIES)?,
        &NAVIES_VIEW,
        NV_TARGET,
    )
}
pub(super) fn tool_bar(r: &Reader<'_>, image: u64) -> Result<u64> {
    root_at(
        r,
        image,
        view(r, image, SLOT_NAVIES)?,
        &NAVIES_VIEW,
        NV_TOOLBAR,
    )
}
pub(super) fn bottom_bar(r: &Reader<'_>, image: u64) -> Result<u64> {
    root_at(
        r,
        image,
        view(r, image, SLOT_BOTTOM)?,
        &BOTTOM_BAR,
        BOTTOM_ROOT,
    )
}
/// Windows of the displayed task force entries, in panel order.
pub(super) fn entry_windows(r: &Reader<'_>, image: u64) -> Result<Vec<u64>> {
    let abi = r.string_abi();
    let v = view(r, image, SLOT_NAVIES)?;
    let (_, data, count) = r.array_header(v + fld(abi, &NAVIES_VIEW, NV_ENTRIES)?)?;
    if count > 64 {
        return Err(Error::new(
            "invalid_array",
            "Task force entries exceed bound",
        ));
    }
    let mut out = Vec::new();
    for i in 0..count as u64 {
        let entry = r.u64(data + i * 8)?;
        let window = r.u64(entry + fld(abi, &ENTRY, ENTRY_WINDOW)?)?;
        if let Some(w) = gui_tree::container(r, window, image)? {
            out.push(w);
        }
    }
    Ok(out)
}
pub(super) fn grid_items(r: &Reader<'_>, grid: u64) -> Result<Vec<u64>> {
    let (_, data, count) = r.array_header(grid + fld(r.string_abi(), &GRID, GRID_ITEMS)?)?;
    if count > 256 {
        return Err(Error::new("invalid_gui", "Grid item list exceeds bound"));
    }
    (0..count as u64).map(|i| r.u64(data + i * 8)).collect()
}
pub(super) fn text_at(r: &Reader<'_>, widget: u64) -> Result<String> {
    Ok(super::special_projects::plain(&r.string_bounded(
        widget + fld(r.string_abi(), &TEXT_BOX, TEXT)?,
        256,
    )?))
}
pub(super) fn label_at(r: &Reader<'_>, button: u64) -> Result<String> {
    Ok(super::special_projects::plain(&r.string_bounded(
        button + fld(r.string_abi(), &BUTTON, BUTTON_TEXT)?,
        160,
    )?))
}
pub(super) fn child_of(r: &Reader<'_>, image: u64, parent: u64, name: &str) -> Result<u64> {
    gui_tree::child(r, image, parent, name)?
        .ok_or_else(|| Error::new("gui_target_unavailable", format!("{name} not found")))
}
pub(super) fn window_of(r: &Reader<'_>, image: u64, parent: u64, name: &str) -> Result<u64> {
    gui_tree::container(r, child_of(r, image, parent, name)?, image)?
        .ok_or_else(|| Error::new("invalid_gui", format!("{name} is not a window")))
}

// ---- fleet panel, cards, entries, mission bar, region view -------------------------------------
const REGION_VIEW_SLOT: u64 = 0xd0;
// 1.19.4: view root 0x430 -> 0x490 (live: CCountryNavalRegionView +0x490 is `navalregionview`).
const REGION_ROOT: u64 = 0x490;
/// Edit boxes (`fleet_name`, `unit_name`) keep their text at +0x3b8 (read live on 26 October 2026).
// 1.19.4: CEditBox text 0x3b8 -> 0x3c8 (live: `fleet_name` +0x3c8 reads "Kriegsmarine").
const EDIT_TEXT: u64 = 0x3c8;
/// 1.19.4: a fleet founded in game (default name, e.g. "German Reich Flotta 1") leaves the edit
/// buffer empty and shows its name only in the box's `CInstantTextObject` (edit +0x190, vtable
/// 0x36c04b8, text +0x178); "Kriegsmarine" reads the same in both (live, 31 October 2026).
const EDIT_SHOWN: u64 = 0x190;
const SHOWN_VTABLE: u64 = 0x36c04b8;
const SHOWN_TEXT: u64 = 0x178;
/// The Linux build keeps no UTF-8 copy of an edit box's text: only the editor's UTF-32
/// `std::wstring` at +0xb0, the buffer the Linux focus search box reads ("Kriegsmarine" in
/// `fleet_name`, live on 5 November 2026).
const LINUX_EDIT_WIDE: u64 = 0xb0;
/// Text typed into a `CEditBox` (`widget` is the box object); `mac_text` is its macOS UTF-8 copy.
pub(super) fn typed_text(r: &Reader<'_>, widget: u64, mac_text: u64) -> Result<String> {
    let abi = r.string_abi();
    if abi == crate::memory::StringAbi::LibStdCxx {
        return r.wstring_bounded(widget + LINUX_EDIT_WIDE, 160);
    }
    r.string_bounded(widget + fld(abi, &EDIT_BOX, mac_text)?, 160)
}
/// The text typed into an edit box exactly, spaces kept (edit_text collapses runs of spaces and
/// drops a trailing one, so a typed space cannot be verified through it).
pub(super) fn edit_text_raw(r: &Reader<'_>, widget: u64) -> Result<String> {
    Ok(typed_text(r, widget, EDIT_TEXT)?
        .chars()
        .filter(|c| !c.is_control())
        .collect())
}
pub(super) fn edit_text(r: &Reader<'_>, image: u64, widget: u64) -> Result<String> {
    let abi = r.string_abi();
    let typed = super::special_projects::plain(&typed_text(r, widget, EDIT_TEXT)?);
    if !typed.is_empty() {
        return Ok(typed);
    }
    let shown = r.u64(widget + fld(abi, &EDIT_BOX, EDIT_SHOWN)?)?;
    if shown == 0 || r.u64(shown)? != image + img(abi, SHOWN_VTABLE)? {
        return Ok(typed);
    }
    Ok(super::special_projects::plain(&r.string_bounded(
        shown + fld(abi, &SHOWN, SHOWN_TEXT)?,
        160,
    )?))
}
/// Whether the Strategic Navy map mode is on (its fleet bar is shown only there).
pub(super) fn navy_mode(r: &Reader<'_>, image: u64) -> Result<bool> {
    gui_tree::visible(r, bottom_bar(r, image)?)
}
pub(super) fn panel_open(r: &Reader<'_>, image: u64) -> Result<bool> {
    gui_tree::visible(r, panel(r, image)?)
}
/// The fleet header window of the open fleet panel.
pub(super) fn header(r: &Reader<'_>, image: u64) -> Result<Option<u64>> {
    let root = panel(r, image)?;
    if !gui_tree::visible(r, root)? {
        return Ok(None);
    }
    let list = window_of(r, image, root, "detailed_fleet_list")?;
    let grid = child_of(r, image, list, "detailed_fleet_box")?;
    let Some(item) = grid_items(r, grid)?.first().copied() else {
        return Ok(None);
    };
    gui_tree::container(r, item_window(r, item)?, image)
}
/// Name of the fleet the open panel shows.
pub(super) fn panel_fleet(r: &Reader<'_>, image: u64) -> Result<Option<String>> {
    let Some(header) = header(r, image)? else {
        return Ok(None);
    };
    let name = child_of(r, image, header, "fleet_name")?;
    Ok(Some(edit_text(r, image, name)?))
}
/// Screen rectangle of a header widget.
pub(super) fn header_rect(r: &Reader<'_>, image: u64, name: &str) -> Result<Rect> {
    let header = header(r, image)?
        .ok_or_else(|| Error::new("gui_target_unavailable", "Fleet panel is not open"))?;
    gui_tree::rect(r, image, child_of(r, image, header, name)?, GAME)
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Card {
    pub frame: Rect,
    pub reserve: bool,
    pub task_forces: i32,
}
/// Fleet cards of the bottom bar, in bar order (own fleets, then the reserve fleet).
pub(super) fn cards(r: &Reader<'_>, image: u64) -> Result<Vec<Card>> {
    let bar = bottom_bar(r, image)?;
    let centering = window_of(r, image, bar, "centering_box")?;
    let grid = child_of(r, image, centering, "fleets_box")?;
    let mut out = Vec::new();
    for item in grid_items(r, grid)? {
        let Some(window) = gui_tree::container(r, item_window(r, item)?, image)? else {
            continue;
        };
        let frame = child_of(r, image, window, "portrait_frame")?;
        let count = child_of(r, image, window, "taskforce_count")?;
        let reserve = gui_tree::child(r, image, window, "btn_disband_navy")?.is_none();
        out.push(Card {
            frame: gui_tree::rect_unclipped(r, image, frame, GAME)?,
            reserve,
            task_forces: text_at(r, count)?.trim().parse().unwrap_or(0),
        });
    }
    Ok(out)
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entry {
    pub name: String,
    pub select: Rect,
    pub selected: bool,
    pub y: i32,
    /// The game shows the entry: a panel holding more task forces than its list has rows hides the rows
    /// outside its view (live 129, g129a: the sixth task force of a fleet).
    pub shown: bool,
    /// A window stands for the entry now (false: a list recycling fewer windows than task forces
    /// holds none for it; `select` is then empty and the list must scroll).
    pub placed: bool,
}
/// Task force entries of the open panel with their select button state.
pub(super) fn entries(r: &Reader<'_>, image: u64) -> Result<Vec<Entry>> {
    let abi = r.string_abi();
    let v = view(r, image, SLOT_NAVIES)?;
    let (_, tf_data, tf_count) = r.array_header(v + fld(abi, &NAVIES_VIEW, NV_TASK_FORCES)?)?;
    if tf_count > 64 {
        return Err(Error::new("invalid_array", "Task force list exceeds bound"));
    }
    let windows = entry_windows(r, image)?;
    let mut flags = Vec::with_capacity(windows.len());
    for window in &windows {
        flags.push(gui_tree::visible(r, *window)?);
    }
    let mut tf_names = Vec::with_capacity(tf_count);
    for index in 0..tf_count as u64 {
        let tf = r.u64(tf_data + 8 * index)?;
        tf_names.push(r.string_bounded(tf + fld(abi, &TASK_FORCE, TF_NAME)?, 128)?);
    }
    // Each entry window shows its task force's name in its `unit_name` box (naviesview.gui
    // taskforce_view_entry): rows are matched by that name, so a pooled list with spare windows,
    // a list that recycles fewer windows than task forces, or windows in another order all map.
    // live 141 (s141A, #525): the index rules alone failed on a fleet of six task forces.
    let window_names: Vec<Option<String>> =
        windows.iter().map(|w| window_name(r, image, *w)).collect();
    let picked = match_rows(&tf_names, &windows, &flags, &window_names).ok_or_else(|| {
        Error::new(
            "invalid_gui",
            format!(
                "Task force list and shown entries disagree: {tf_count} task forces, {} entry windows, {} shown, {} named",
                windows.len(),
                flags.iter().filter(|f| **f).count(),
                window_names.iter().filter(|n| n.is_some()).count()
            ),
        )
    })?;
    let mut out = Vec::new();
    for (name, row) in tf_names.into_iter().zip(picked) {
        let Some((window, shown)) = row else {
            // no window stands for it now: the list must scroll to bring it in
            out.push(Entry {
                name,
                select: Rect {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                },
                selected: false,
                y: 0,
                shown: false,
                placed: false,
            });
            continue;
        };
        let select = child_of(r, image, window, "select_btn")?;
        let rect = gui_tree::rect_unclipped(r, image, select, GAME)?;
        let label = label_at(r, select)?;
        let top = gui_tree::rect_unclipped(
            r,
            image,
            child_of(r, image, window, "background_sprite")?,
            GAME,
        )?;
        out.push(Entry {
            name,
            select: rect,
            selected: label.eq_ignore_ascii_case("back"),
            y: top.y,
            shown,
            placed: true,
        });
    }
    Ok(out)
}
/// The task force name an entry window shows (its `unit_name` edit box); None when unreadable or
/// empty.
fn window_name(r: &Reader<'_>, image: u64, window: u64) -> Option<String> {
    let edit = gui_tree::child(r, image, window, "unit_name").ok()??;
    edit_text(r, image, edit)
        .ok()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
}
/// Whether a shown name stands for a task force name: equal ignoring case and spacing, or a cut
/// copy of it (a long name may be cut in the box).
fn names_match(shown: &str, name: &str) -> bool {
    let norm = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let (a, b) = (norm(shown), norm(name));
    a == b || (a.chars().count() >= 20 && b.starts_with(&a))
}
/// Per task force (list order) the entry window standing for it and whether it is shown; None for
/// a task force no window stands for (a list that recycles fewer windows than task forces: it
/// must scroll). By the windows' shown names when they read: every task force takes an unused
/// window of its name (a shown one first), and every shown named window must be taken (else the
/// reads disagree and the index rules decide). Without names: the index rules (entry_rows), then
/// the first windows of a pool longer than the list when no window past the task forces is shown.
pub(super) fn match_rows<T: Copy>(
    task_forces: &[String],
    windows: &[T],
    shown: &[bool],
    names: &[Option<String>],
) -> Option<Vec<Option<(T, bool)>>> {
    if shown.len() != windows.len() || names.len() != windows.len() {
        return None;
    }
    if names.iter().any(Option::is_some) {
        let mut used = vec![false; windows.len()];
        let mut rows = Vec::with_capacity(task_forces.len());
        for tf in task_forces {
            let fits =
                |j: usize| !used[j] && names[j].as_deref().is_some_and(|n| names_match(n, tf));
            let pick = (0..windows.len())
                .find(|&j| fits(j) && shown[j])
                .or_else(|| (0..windows.len()).find(|&j| fits(j)));
            if let Some(j) = pick {
                used[j] = true;
            }
            rows.push(pick.map(|j| (windows[j], shown[j])));
        }
        let stray = (0..windows.len()).any(|j| shown[j] && names[j].is_some() && !used[j]);
        if !stray && rows.iter().any(Option::is_some) {
            return Some(rows);
        }
    }
    if let Some(rows) = entry_rows(windows, shown, task_forces.len()) {
        return Some(rows.into_iter().map(Some).collect());
    }
    let n = task_forces.len();
    (windows.len() > n && !shown[n..].iter().any(|s| *s))
        .then(|| (0..n).map(|j| Some((windows[j], shown[j]))).collect())
}
/// The entry windows that stand for the task forces, in list order, with whether each is shown: the shown windows
/// when they are as many as the task forces (the view keeps spare windows hidden); else every window when the
/// windows are exactly as many (a list with more task forces than rows hides those outside its view); else None.
pub(super) fn entry_rows<T: Copy>(
    windows: &[T],
    shown: &[bool],
    task_forces: usize,
) -> Option<Vec<(T, bool)>> {
    let visible: Vec<(T, bool)> = windows
        .iter()
        .zip(shown)
        .filter(|(_, s)| **s)
        .map(|(w, _)| (*w, true))
        .collect();
    if visible.len() == task_forces {
        return Some(visible);
    }
    (windows.len() == task_forces && shown.len() == windows.len())
        .then(|| windows.iter().copied().zip(shown.iter().copied()).collect())
}
/// Mission bar button: (rectangle, raw state: 0 normal, 2 armed, 3 disabled).
pub(super) fn bar_button(r: &Reader<'_>, image: u64, name: &str) -> Result<(Rect, i32)> {
    let bar = action_bar(r, image)?;
    let button = child_of(r, image, bar, name)?;
    if !gui_tree::shown(r, button)? {
        return Err(Error::new(
            "gui_target_unavailable",
            format!("{name} is not shown"),
        ));
    }
    Ok((
        gui_tree::rect(r, image, button, GAME)?,
        gui_tree::button_state(r, button)?,
    ))
}
/// The naval region view (opened by a left click on a sea region): (name, close button).
pub(super) fn region_view(r: &Reader<'_>, image: u64) -> Result<Option<(String, Rect)>> {
    let view = view(r, image, REGION_VIEW_SLOT)?;
    let root_field = fld(r.string_abi(), &REGION_VIEW, REGION_ROOT)?;
    let Some(root) = gui_tree::container(r, r.u64(view + root_field)?, image)? else {
        return Ok(None);
    };
    if !gui_tree::visible(r, root)? {
        return Ok(None);
    }
    let name = text_at(r, child_of(r, image, root, "region_name")?)?;
    let close = gui_tree::rect(r, image, child_of(r, image, root, "close_button")?, GAME)?;
    Ok(Some((name, close)))
}

// ---- the admiral list -------------------------------------------------------------------------
/// One row of the "Select Commander" list: name, skill level and the portrait rectangle (the
/// portrait is drawn 90 px tall from the bottom of its texture rectangle, as in the army list).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Admiral {
    pub name: String,
    pub skill: String,
    pub icon: Rect,
}
pub(super) fn leader_open(r: &Reader<'_>, image: u64) -> Result<bool> {
    gui_tree::visible(r, leader_root(r, image)?)
}
pub(super) fn leader_rows(r: &Reader<'_>, image: u64) -> Result<Vec<Admiral>> {
    let root = leader_root(r, image)?;
    let list = window_of(r, image, root, "leaders")?;
    let grid = child_of(r, image, list, "leaders_grid")?;
    let mut out = Vec::new();
    for item in grid_items(r, grid)?.into_iter().take(256) {
        let Some(frame) = gui_tree::container(r, item_window(r, item)?, image)? else {
            continue;
        };
        let (Some(name), Some(icon)) = (
            gui_tree::child(r, image, frame, "name")?,
            gui_tree::child(r, image, frame, "leader_icon")?,
        ) else {
            continue;
        };
        let skill = match gui_tree::child(r, image, frame, "skill")? {
            Some(s) => text_at(r, s)?,
            None => String::new(),
        };
        if let Ok(rect) = gui_tree::rect_unclipped(r, image, icon, GAME) {
            out.push(Admiral {
                name: text_at(r, name)?,
                skill,
                icon: rect,
            });
        }
    }
    Ok(out)
}
/// Visible band (top, bottom) of the list rows: from the sort header to the Unassign button.
pub(super) fn leader_band(r: &Reader<'_>, image: u64) -> Result<(i32, i32)> {
    let root = leader_root(r, image)?;
    let header = gui_tree::rect_unclipped(r, image, child_of(r, image, root, "sort_name")?, GAME)?;
    let footer = gui_tree::rect_unclipped(
        r,
        image,
        child_of(r, image, root, "no_leader_button")?,
        GAME,
    )?;
    Ok((header.y + header.h, footer.y))
}
pub(super) fn leader_button(r: &Reader<'_>, image: u64, name: &str) -> Result<Rect> {
    let root = leader_root(r, image)?;
    gui_tree::rect(r, image, child_of(r, image, root, name)?, GAME)
}
pub(super) const PORTRAIT_DRAWN: i32 = 90;

/// The bottom bar's "+" card (new fleet from the selected task forces): (rectangle, state; 3 disabled).
pub(super) fn new_fleet_card(r: &Reader<'_>, image: u64) -> Result<(Rect, i32)> {
    let bar = bottom_bar(r, image)?;
    let centering = window_of(r, image, bar, "centering_box")?;
    let card = window_of(r, image, centering, "new_fleet_window")?;
    let button = child_of(r, image, card, "portrait_btn")?;
    // The plain button reads disabled (3) at all times; the highlighted twin is shown only while
    // task forces are selected, which is when the card works (seen live 26 October 2026).
    let lit = gui_tree::shown(r, child_of(r, image, card, "portrait_highlighted_btn")?)?;
    Ok((
        gui_tree::rect(r, image, button, GAME)?,
        if lit { 0 } else { 3 },
    ))
}

// ---- debug dump ------------------------------------------------------------------------------
fn printable(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| !c.is_control() || c == '\u{11}' || c == '\u{12}' || c == '\u{13}')
}
fn dump_widget(r: &Reader<'_>, image: u64, pointer: u64, depth: usize) -> Result<Value> {
    let object = gui_tree::container(r, pointer, image)?;
    let base = match object {
        Some(o) => o + fld(r.string_abi(), &CONTAINER, 0x30)?,
        None => pointer,
    };
    let name = gui_tree::name(r, base, image)?;
    let class = r.u64(base)?.wrapping_sub(image);
    let shown = gui_tree::shown(r, base).unwrap_or(false);
    let rect = gui_tree::rect_unclipped(r, image, base, GAME)
        .ok()
        .map(|x| json!([x.x, x.y, x.w, x.h]));
    let mut v = json!({"name":name,"vt":format!("{class:#x}"),"shown":shown,"rect":rect});
    if let Some(c) = object {
        v["visible"] = json!(gui_tree::visible(r, c)?);
        if depth > 0 {
            let mut kids = Vec::new();
            for child in gui_tree::children(r, c)? {
                kids.push(dump_widget(r, image, child, depth - 1)?);
            }
            v["children"] = Value::Array(kids);
        }
    } else {
        if let Ok(t) = text_at(r, base) {
            if printable(&t) && t.len() < 200 {
                v["text"] = json!(t);
            }
        }
        if let Ok(t) = label_at(r, base) {
            if printable(&t) && t.len() < 200 {
                v["label"] = json!(t);
            }
        }
        if let Ok(s) = gui_tree::button_state(r, base) {
            v["state"] = json!(s);
        }
    }
    Ok(v)
}
/// Debug: dump the tree below a named root.
pub(super) fn dump(process: &dyn Process, args: &Map<String, Value>) -> Result<Value> {
    let which = args.get("root").and_then(Value::as_str).unwrap_or("panel");
    let depth = args
        .get("depth")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .min(8) as usize;
    let index = args.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
    let path: Vec<String> = args
        .get("path")
        .and_then(Value::as_str)
        .map(|p| {
            p.split('/')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    read(process, |r, image| {
        let mut base = match which {
            "panel" => panel(r, image)?,
            "action" => action_bar(r, image)?,
            "leaders" => leader_root(r, image)?,
            "target" => target_bar(r, image)?,
            "toolbar" => tool_bar(r, image)?,
            "bottom" => bottom_bar(r, image)?,
            custom if custom.starts_with("view:") => {
                // view:<slot hex>:<field hex> (debug: any interface-manager view's window field).
                let mut parts = custom.split(':').skip(1);
                let parse = |p: Option<&str>| {
                    p.and_then(|v| u64::from_str_radix(v.trim_start_matches("0x"), 16).ok())
                        .ok_or_else(|| {
                            Error::new("invalid_arguments", "view:<slot hex>:<field hex>")
                        })
                };
                let (slot, field) = (parse(parts.next())?, parse(parts.next())?);
                root_at(r, image, view(r, image, slot)?, &view_class(slot), field)?
            }
            "entry" => *entry_windows(r, image)?
                .get(index)
                .ok_or_else(|| Error::new("invalid_target", "No such entry"))?,
            _ => return Err(Error::new("invalid_arguments", "Unknown root")),
        };
        for step in &path {
            let object = gui_tree::container(r, base, image)?.unwrap_or(base);
            base = gui_tree::child(r, image, object, step)?
                .ok_or_else(|| Error::new("gui_target_unavailable", format!("{step} not found")))?;
        }
        if args.get("items").and_then(Value::as_bool).unwrap_or(false) {
            let mut out = Vec::new();
            for item in grid_items(r, base)? {
                let frame = item_window(r, item)?;
                out.push(dump_widget(r, image, frame_base(r, image, frame)?, depth)?);
            }
            return Ok(Value::Array(out));
        }
        dump_widget(r, image, base, depth)
    })
}
/// GUI-object base of a grid item's window pointer (stored as the object or as its base).
pub(super) fn frame_base(r: &Reader<'_>, image: u64, frame: u64) -> Result<u64> {
    match gui_tree::container(r, frame, image)? {
        Some(object) => Ok(object),
        None => Ok(frame),
    }
}
