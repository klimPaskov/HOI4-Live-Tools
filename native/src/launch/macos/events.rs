//! Open event windows and answering them with ordinary clicks. Option
//! entries have no laid-out sprite, so their rectangles come from the live
//! event picture's rectangle and the live local positions of the picture and
//! the options grid (the engine lays the grid out from the window's .gui).
//! Only the newest window (drawn on top) is answered; verified when exactly
//! that event window closes.
use super::ui::{close_menu, read, settled, wait_up_to};
use crate::{
    error::{Error, Result},
    game,
    gui_tree::{self, Rect},
    memory::Reader,
    platform::{
        game_input::{Capture, GameInput},
        Process,
    },
    xlayout::{fld, img, optional, Class},
};
use serde_json::{json, Value};

struct Ui {
    gui: u64,
    popups: u64,
    /// Popup-list entries of event windows point at this secondary vtable.
    event_window_vtable: u64,
    root: u64,
    event: u64,
    event_id: u64,
    container_vtable: u64,
    container_base: u64,
    grid_items: u64,
    item_container: u64,
    grid_position: u64,
    grid_slot: u64,
    /// The grid's screen transform (f32 x, -y of its top-left corner, game pixels), kept by
    /// the game's layout pass; covers windows whose options move below a variable text.
    grid_screen: u64,
    icon_position: u64,
    text: u64,
    manager: u64,
    peace_view: u64,
    peace_window: u64,
}
/// macOS Mach-O 089EA519, mapped live on 18 October 2026 from the event
/// germany_mefo_bills.3: the options grid's local position (215, -1) and slot
/// (300, 47) and the picture's local position (5, 5) match eventwindow.gui,
/// and the computed option centre lies on the drawn option.
const MACOS: Ui = Ui {
    gui: 0x4c0,
    popups: 0xa70,
    event_window_vtable: 0x35e5c88,
    root: 0x28,
    event: 0x40,
    event_id: 0x18,
    container_vtable: 0x36ba978,
    container_base: 0x30,
    grid_items: 0x190,
    item_container: 0x10,
    grid_position: 0x70,
    grid_slot: 0xd4,
    // Live 8 Nov 2026 (BBA_italo_ethiopian_war_events.01, EventWindow_leader): (793, -596)
    // here, the window origin 678 + the grid's gui x 115; the centres it gives lay on both
    // drawn options. The local transform (115, -10) sits at +0x2e0.
    grid_screen: 0x320,
    // 1.19.4: CIcon fields +8 (live: the news picture's local position (59, 91) of
    // eventwindow.gui sits at +0xfc; grid position +0x70 and slot +0xd4 unchanged).
    icon_position: 0xfc,
    text: 0x100,
    manager: 0x670,
    peace_view: 0x240,
    peace_window: 0x43a0,
};
/// Owners of the fields above (macOS 1.19.4.1 RTTI names and vtables). The
/// GUI object at idler+0x4c0, the interface manager, grid items and text
/// widgets have no reviewed class yet; their Linux offsets need an anchor
/// function.
const IDLER: Class = Class::new("CInGameIdler", 0x35089d8);
const GAME_GUI: Class = Class::new("idler.gui", 0);
const MANAGER: Class = Class::new("idler.manager", 0);
const EVENT_WINDOW: Class = Class::new("CEventWindow", 0x35e5c88);
const EVENT: Class = Class::new("CEvent", 0x34fbb48);
const CONTAINER: Class = Class::new("CContainerWindow", 0x36ba978);
const GRID: Class = Class::new("CStandardGridBox", 0x36cca80);
const GRID_ITEM: Class = Class::new("grid.item", 0);
const ICON: Class = Class::new("CIcon", 0x36b6880);
const TEXT_BOX: Class = Class::new("gui.text", 0);
const PEACE: Class = Class::new("CPeaceConferenceWindow", 0x362a5b8);
const GAME: (u32, u32) = (1920, 1080);

/// The layout for this build (macOS values translated through xlayout).
fn ui(r: &Reader<'_>) -> Result<Ui> {
    let abi = r.string_abi();
    let m = &MACOS;
    Ok(Ui {
        gui: fld(abi, &IDLER, m.gui)?,
        popups: crate::xlayout::list_field(abi, &GAME_GUI, m.popups)?,
        event_window_vtable: img(abi, m.event_window_vtable)?,
        root: fld(abi, &EVENT_WINDOW, m.root)?,
        event: fld(abi, &EVENT_WINDOW, m.event)?,
        event_id: fld(abi, &EVENT, m.event_id)?,
        container_vtable: img(abi, m.container_vtable)?,
        container_base: fld(abi, &CONTAINER, m.container_base)?,
        grid_items: fld(abi, &GRID, m.grid_items)?,
        item_container: fld(abi, &GRID_ITEM, m.item_container)?,
        grid_position: optional(abi, fld(abi, &GRID, m.grid_position))?,
        grid_slot: optional(abi, fld(abi, &GRID, m.grid_slot))?,
        grid_screen: m.grid_screen,
        icon_position: optional(abi, fld(abi, &ICON, m.icon_position))?,
        text: fld(abi, &TEXT_BOX, m.text)?,
        manager: optional(abi, fld(abi, &IDLER, m.manager))?,
        peace_view: optional(abi, fld(abi, &MANAGER, m.peace_view))?,
        peace_window: optional(abi, fld(abi, &PEACE, m.peace_window))?,
    })
}
/// The peace conference window object (null while none was opened).
fn peace_window(r: &Reader<'_>, image: u64) -> Result<u64> {
    let u = ui(r)?;
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let view = r.u64(r.u64(idler + u.manager)? + u.peace_view)?;
    r.u64(view + u.peace_window)
}
/// GUI-object base of a container given its object pointer.
fn base_of(r: &Reader<'_>, image: u64, object: u64) -> Result<u64> {
    let u = ui(r)?;
    if r.u64(object)? != image + u.container_vtable {
        return Err(Error::new("invalid_gui", "Event container required"));
    }
    Ok(object + u.container_base)
}
fn find(r: &Reader<'_>, image: u64, object: u64, name: &str, depth: u32) -> Result<Option<u64>> {
    for child in gui_tree::children(r, object)? {
        if gui_tree::name(r, child, image)?.as_deref() == Some(name) {
            return Ok(Some(child));
        }
        if depth < 5 {
            if let Some(inner) = gui_tree::container(r, child, image)? {
                if let Some(found) = find(r, image, inner, name, depth + 1)? {
                    return Ok(Some(found));
                }
            }
        }
    }
    Ok(None)
}
fn pair(r: &Reader<'_>, address: u64) -> Result<(i32, i32)> {
    Ok((r.i32(address)?, r.i32(address + 4)?))
}

#[derive(Clone, Debug, PartialEq)]
struct Open {
    event: u64,
    /// The window object itself (the popup-list entry is its secondary base: the in-process answer names
    /// the window, as the window's own option click reads it).
    window: u64,
    id: String,
    title: String,
    /// The event's own text (Description text box), read from memory.
    description: String,
    /// The leader shown in leader/operative layouts (leader_fullname), when present.
    leader: Option<String>,
    options: Vec<String>,
    centres: Option<Vec<(f64, f64)>>,
    /// News windows: options are found on screen below this point within
    /// this column (centre x, half width, top y).
    scan: Option<(f64, f64, f64)>,
    /// The window's bottom edge on screen (None: unread): a scan for option bars stops there.
    bottom: Option<f64>,
    /// Root window name of the event layout (EventWindow, EventWindow_News, ...).
    layout: String,
}

/// A failed Windows text read must not look like a genuinely empty widget.
/// The other controllers still use the window and its input geometry without text.
fn event_text(
    r: &Reader<'_>,
    widget: Option<u64>,
    text_offset: u64,
    field: &str,
    limit: usize,
) -> Result<String> {
    let text = match widget {
        Some(t) => r.string_bounded(t + text_offset, limit),
        None => Err(Error::new(
            "unsupported_field",
            format!("The event window has no readable {field} widget."),
        )),
    };
    if r.string_abi() == crate::memory::StringAbi::Msvc {
        text
    } else {
        Ok(text.unwrap_or_default())
    }
}

fn open_events(r: &Reader<'_>, image: u64) -> Result<Vec<Open>> {
    let u = ui(r)?;
    let observing_windows = r.string_abi() == crate::memory::StringAbi::Msvc;
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let gui = r.u64(idler + u.gui)?;
    let (_, data, count) = r.array_header(gui + u.popups)?;
    if observing_windows && count > 32 {
        return Err(Error::new(
            "unsupported_field",
            "Cannot inspect every open popup.",
        ));
    }
    let mut out = Vec::new();
    for index in 0..count.min(32) as u64 {
        let entry = r.u64(data + index * 8)?;
        if r.u64(entry)? != image + u.event_window_vtable {
            continue;
        }
        let root = r.u64(entry + u.root)?;
        let Some(window) = gui_tree::container(r, base_of(r, image, root)?, image)? else {
            if observing_windows {
                return Err(Error::new(
                    "invalid_gui",
                    "The event window is unavailable.",
                ));
            }
            continue;
        };
        if !gui_tree::visible(r, window)? {
            continue;
        }
        let event = r.u64(entry + u.event)?;
        let id = r.string_bounded(event + u.event_id, 128)?;
        // the way from the secondary base to the window object: the Itanium ABI keeps the offset-to-top two slots before
        // the vtable, MSVC the base's offset in the complete object locator the slot before it leads to
        let to_top = if r.string_abi() == crate::memory::StringAbi::Msvc {
            let locator = r.u64(image + u.event_window_vtable - 8)?;
            -i64::from(r.i32(locator + 4)?)
        } else {
            r.u64(image + u.event_window_vtable - 16)? as i64
        };
        // (named `object`: the GUI container `window` above stays the one the widget finds walk; s6u: shadowing
        // it made every read with an event open fail "Event options not found")
        let object = entry.wrapping_add_signed(to_top);
        let kind = gui_tree::name(r, base_of(r, image, root)?, image)?.unwrap_or_default();
        let text_of = |name: &str, limit| {
            event_text(r, find(r, image, window, name, 0)?, u.text, name, limit)
        };
        let title = text_of("Title", 256)?;
        let description = plain_text(&text_of("Description", 4096)?);
        let leader = if observing_windows {
            None
        } else {
            Some(plain_text(&text_of("leader_fullname", 4096)?)).filter(|v| !v.trim().is_empty())
        };
        let grid = find(r, image, window, "options_grid", 0)?
            .ok_or_else(|| Error::new("gui_target_unavailable", "Event options not found"))?;
        let (_, items, n) = r.array_header(grid + u.grid_items)?;
        if observing_windows && n > 8 {
            return Err(Error::new(
                "unsupported_field",
                "Cannot inspect every event option.",
            ));
        }
        let mut options = Vec::new();
        for i in 0..n.min(8) as u64 {
            let item = r.u64(items + i * 8)?;
            let entry = r.u64(item + u.item_container)?;
            let frame = gui_tree::container(r, base_of(r, image, entry)?, image)?
                .ok_or_else(|| Error::new("invalid_gui", "Event option entry required"))?;
            let text = event_text(
                r,
                gui_tree::child(r, image, frame, "Name")?,
                u.text,
                "Name",
                256,
            )?;
            options.push(text);
        }
        // The Windows observer needs only what the window says. Its input geometry
        // is not mapped, so never follow those pointers to estimate click positions.
        if observing_windows {
            out.push(Open {
                event,
                window: object,
                id,
                title,
                description,
                leader,
                options,
                centres: None,
                scan: None,
                bottom: None,
                layout: kind,
            });
            continue;
        }
        // where to click: a build whose table lacks a place on the grid still answers what the event says
        let (centres, scan) = match option_centres(r, image, window, grid, &kind, options.len()) {
            Err(e) if unplaced(r, &e) => (None, None),
            found => found?,
        };
        // the window's bottom edge: a container has no sprite of its own to measure, so the
        // window's own Background sprite gives it (builder 284I, w10f: every read was 'window
        // bottom None', and the scan's last bar, the commanders' row at y 995 under
        // EventWindow_Operative, took the click 8 times while the option bar stood at 712-750)
        let bottom = gui_tree::rect(r, image, window, GAME)
            .ok()
            .or_else(|| {
                find(r, image, window, "Background", 0)
                    .ok()
                    .flatten()
                    .and_then(|b| gui_tree::rect(r, image, b, GAME).ok())
            })
            .map(|w| f64::from(w.y + w.h))
            .filter(|b| *b > 0.0 && *b <= f64::from(GAME.1));
        out.push(Open {
            event,
            window: object,
            id,
            title,
            description,
            leader,
            options,
            centres,
            scan,
            bottom,
            layout: kind,
        });
    }
    note_seen(&out);
    Ok(out)
}
type Centres = (Option<Vec<(f64, f64)>>, Option<(f64, f64, f64)>);
/// Option centres from the live picture rectangle and local layout (the
/// plain window keeps picture and options in bottom_Window). The news window
/// moves its options below a description of variable height, so it yields
/// a screen column to search instead. Unreviewed variants yield neither.
fn option_centres(
    r: &Reader<'_>,
    image: u64,
    window: u64,
    grid: u64,
    kind: &str,
    count: usize,
) -> Result<Centres> {
    let u = ui(r)?;
    // The options grid's own screen position from the game's layout pass, so a description
    // of any length needs no capture. Trusted only when its x agrees with the window origin
    // from the layout's anchor sprite: a window not laid out yet keeps a stale transform
    // (live: (150, 24) for a window queued behind two others).
    if let Some(left) = grid_left(r, image, window, grid, kind)? {
        if let Some(centres) = grid_centres(r, grid, &u, count)? {
            if (centres[0].0 - f64::from(left) - grid_half(r, grid, &u)?).abs() <= 3.0 {
                return Ok((Some(centres), None));
            }
        }
    }
    if kind == "EventWindow_leader" {
        // eventwindow.gui: leader_frame at (35, 116) of the window, options_grid at x 115,
        // 300 px slots, below a description of variable height: scan the option column
        // under the portrait (seen live, BBA_italo_ethiopian_war_events.01).
        let Some(frame) = find(r, image, window, "leader_frame", 0)? else {
            return Ok((None, None));
        };
        let f = gui_tree::rect(r, image, frame, GAME)?;
        let left = f.x - 35 + 115;
        let _ = (grid, count);
        return Ok((
            None,
            Some((f64::from(left) + 150.0, 120.0, f64::from(f.y + f.h + 10))),
        ));
    }
    if kind == "EventWindow_Operative" {
        // eventwindow.gui: agency_insignia at (361, 35), options_grid at x 90 (300 px slots)
        // in bottom_Window under the operative's portrait and description. Not yet seen live.
        let Some(insignia) = find(r, image, window, "agency_insignia", 0)? else {
            return Ok((None, None));
        };
        let f = gui_tree::rect(r, image, insignia, GAME)?;
        let left = f.x - 361 + 90;
        return Ok((
            None,
            Some((f64::from(left) + 150.0, 120.0, f64::from(f.y - 35 + 250))),
        ));
    }
    if kind != "EventWindow" && kind != "EventWindow_News" {
        return Ok((None, None));
    }
    let Some(picture) = find(r, image, window, "event_picture", 0)? else {
        return Ok((None, None));
    };
    let Rect { x, y, h, .. } = gui_tree::rect(r, image, picture, GAME)?;
    let (px, py) = pair(r, picture + u.icon_position)?;
    let (gx, gy) = pair(r, grid + u.grid_position)?;
    let (sw, sh) = pair(r, grid + u.grid_slot)?;
    if !(1..=800).contains(&sw) || !(1..=200).contains(&sh) || px.abs() > 800 || gx.abs() > 800 {
        return Err(Error::new(
            "invalid_gui_geometry",
            "Bounded event layout required",
        ));
    }
    let left = x - px + gx;
    if kind == "EventWindow_News" {
        let centre = f64::from(left) + f64::from(sw) / 2.0;
        return Ok((
            None,
            Some((centre, f64::from(sw) / 2.0 - 30.0, f64::from(y + h + 20))),
        ));
    }
    let top = y - py + gy;
    Ok((
        Some(
            (0..count)
                .map(|i| {
                    (
                        f64::from(left) + f64::from(sw) / 2.0,
                        f64::from(top) + f64::from(sh) * (i as f64 + 0.5),
                    )
                })
                .collect(),
        ),
        None,
    ))
}
/// Screen x of the options grid's left edge implied by the layout's anchor sprite (the
/// picture, the leader frame or the agency insignia), None for unreviewed layouts.
fn grid_left(
    r: &Reader<'_>,
    image: u64,
    window: u64,
    grid: u64,
    kind: &str,
) -> Result<Option<i32>> {
    let u = ui(r)?;
    let anchored = |name: &str, local: Option<i32>, grid_x: i32| -> Result<Option<i32>> {
        let Some(sprite) = find(r, image, window, name, 0)? else {
            return Ok(None);
        };
        let Ok(f) = gui_tree::rect(r, image, sprite, GAME) else {
            return Ok(None);
        };
        let local = match local {
            Some(v) => v,
            None => pair(r, sprite + u.icon_position)?.0,
        };
        Ok(Some(f.x - local + grid_x))
    };
    let (gx, _) = pair(r, grid + u.grid_position)?;
    match kind {
        "EventWindow" | "EventWindow_News" => anchored("event_picture", None, gx),
        // eventwindow.gui: leader_frame at x 25 inside leader_picture_container at x 10.
        "EventWindow_leader" => anchored("leader_frame", Some(35), gx),
        "EventWindow_Operative" => anchored("agency_insignia", Some(361), gx),
        _ => Ok(None),
    }
}
fn grid_half(r: &Reader<'_>, grid: u64, u: &Ui) -> Result<f64> {
    Ok(f64::from(pair(r, grid + u.grid_slot)?.0) / 2.0)
}
/// Option centres from the grid's screen transform and slot size; None when the values are
/// not a plausible on-screen grid (the window not laid out yet, or an unmapped build).
fn grid_centres(
    r: &Reader<'_>,
    grid: u64,
    u: &Ui,
    count: usize,
) -> Result<Option<Vec<(f64, f64)>>> {
    let abi = r.string_abi();
    let raw = r.read(grid + optional(abi, fld(abi, &GRID, u.grid_screen))?, 8)?;
    let x = f64::from(f32::from_le_bytes(raw[..4].try_into().unwrap()));
    let y = -f64::from(f32::from_le_bytes(raw[4..].try_into().unwrap()));
    let (sw, sh) = pair(r, grid + u.grid_slot)?;
    Ok(grid_layout(x, y, sw, sh, count))
}
fn grid_layout(x: f64, y: f64, sw: i32, sh: i32, count: usize) -> Option<Vec<(f64, f64)>> {
    if !x.is_finite() || !y.is_finite() || !(1..=800).contains(&sw) || !(1..=200).contains(&sh) {
        return None;
    }
    let (w, h) = (f64::from(GAME.0), f64::from(GAME.1));
    let centres: Vec<(f64, f64)> = (0..count)
        .map(|i| {
            (
                x + f64::from(sw) / 2.0,
                y + f64::from(sh) * (i as f64 + 0.5),
            )
        })
        .collect();
    let inside = |(cx, cy): &(f64, f64)| *cx > 0.0 && *cx < w && *cy > 0.0 && *cy < h;
    (count > 0 && x >= 0.0 && y >= 0.0 && centres.iter().all(inside)).then_some(centres)
}
/// Dark option bars (rows mostly darker than the newspaper) in a column of
/// the capture: (top, bottom) of each band 20..60 px tall, top to bottom.
#[cfg(test)]
fn dark_bands(capture: &Capture, centre: f64, half: f64, from: f64) -> Vec<(f64, f64)> {
    dark_bands_with(capture, centre, half, from, 270)
}
fn dark_bands_with(
    capture: &Capture,
    centre: f64,
    half: f64,
    from: f64,
    threshold: u32,
) -> Vec<(f64, f64)> {
    let dark = |y: f64| {
        let mut n = 0;
        let mut hits = 0;
        let mut x = centre - half;
        while x <= centre + half {
            if let Some((r, g, b)) = capture.rgb(x, y) {
                n += 1;
                if (u32::from(r) + u32::from(g) + u32::from(b)) < threshold {
                    hits += 1;
                }
            }
            x += 10.0;
        }
        n > 0 && hits * 10 >= n * 6
    };
    let mut bands = Vec::new();
    let mut start: Option<f64> = None;
    let mut last = from;
    let mut y = from;
    while y < 1060.0 {
        if dark(y) {
            if start.is_none() {
                start = Some(y);
            }
            last = y;
        } else if let Some(s) = start {
            if y - last > 4.0 {
                if (20.0..=60.0).contains(&(last - s)) {
                    bands.push((s, last));
                }
                start = None;
            }
        }
        y += 2.0;
    }
    bands
}

/// Whether the peace conference window is open (interface manager +0x240
/// holds CPeaceConferenceWindow, whose window is at +0x3da0; macOS 089EA519,
/// found live on 18 October 2026 while closed).
fn peace_conference_open(r: &Reader<'_>, image: u64) -> Result<bool> {
    let window = peace_window(r, image)?;
    // After a conference ends the window pointer is cleared (read_bound seen
    // live on 26 Oct 2026 when the Treaty of Luxembourg window was closed).
    if window < 0x10000 {
        return Ok(false);
    }
    match gui_tree::container(r, base_of(r, image, window)?, image)? {
        Some(object) => gui_tree::visible(r, object),
        None => Ok(false),
    }
}
/// A field this Linux or Windows build's table does not place (`xlayout::UNMAPPED`): that part stays unknown.
fn unplaced(r: &Reader<'_>, e: &Error) -> bool {
    r.string_abi() != crate::memory::StringAbi::LibCxx && e.code == "read_bound"
}
/// `peace_conference_open`, None where this build's table does not place the window.
fn peace_shown(r: &Reader<'_>, image: u64) -> Result<Option<bool>> {
    match peace_conference_open(r, image) {
        Err(e) if unplaced(r, &e) => Ok(None),
        open => open.map(Some),
    }
}
/// Root container of the open peace conference window, None while closed.
/// Same pointer path as `peace_conference_open` (validated only for the
/// closed/open flag; names below it come from peaceconferencewindow.gui).
pub(super) fn peace_root(r: &Reader<'_>, image: u64) -> Result<Option<u64>> {
    if !peace_conference_open(r, image)? {
        return Ok(None);
    }
    let window = peace_window(r, image)?;
    gui_tree::container(r, base_of(r, image, window)?, image)
}
/// The peace conference window's own texts while it is open (the player's
/// current score and the bidding phase), a read of what the window shows.
/// NOT validated live: no conference could be opened in the qualification
/// game (peace, Germany 1936); the window names come from
/// `interface/peaceconferencewindow.gui` and the root offset from
/// `peace_conference_open`.
pub(super) fn peace_status(process: &dyn Process) -> Result<Value> {
    let open = read(process, peace_conference_open)?;
    if !open {
        return Ok(json!({"peace_conference_open":false,"validated":true,
            "route":"A conference opens when a war ends in the player's victory or defeat; hoi4_events reports peace_conference_open. Bidding is done on the conference map: pick an action in the left list (take state, liberate, puppet, force government, take navy, demilitarise, resource rights, reparations, dismantle industry), click states on the map, then End turn in the right panel. No peace tool sends input yet (validated:false).",
            "validated_route":false}));
    }
    let texts = read(process, |r, image| {
        let window = peace_window(r, image)?;
        let text_at = ui(r)?.text;
        let Some(root) = gui_tree::container(r, base_of(r, image, window)?, image)? else {
            return Ok(json!({}));
        };
        let mut out = serde_json::Map::new();
        for name in [
            "current_player",
            "current_score",
            "tension",
            "bidphase_text",
            "scorethisturn_text",
            "remainingturns_text",
        ] {
            if let Some(t) = find(r, image, root, name, 0)? {
                let text = r.string_bounded(t + text_at, 256)?;
                let clean: String = text
                    .chars()
                    .filter(|c| !c.is_control())
                    .collect::<String>()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                out.insert(name.to_string(), json!(clean));
            }
        }
        Ok(Value::Object(out))
    })?;
    Ok(
        json!({"peace_conference_open":true,"texts":texts,"validated":false,
        "note":"text offsets inherited from the diplomacy views; never read with a conference open"}),
    )
}
/// Open events in list order; the last one is drawn on top.
/// What decides `list`'s answer, read cheaply (the popup array and each event window's visibility, the
/// peace screen): the open event windows (entry, visible) and whether the peace conference is open.
type PopupPrint = (Vec<(u64, bool)>, Option<bool>);

fn popup_print(r: &Reader<'_>, image: u64) -> Result<PopupPrint> {
    let u = ui(r)?;
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let gui = r.u64(idler + u.gui)?;
    let (_, data, count) = r.array_header(gui + u.popups)?;
    let mut windows = Vec::new();
    for index in 0..count.min(32) as u64 {
        let entry = r.u64(data + index * 8)?;
        if r.u64(entry)? != image + u.event_window_vtable {
            continue;
        }
        let root = r.u64(entry + u.root)?;
        let visible = match gui_tree::container(r, base_of(r, image, root)?, image)? {
            Some(window) => gui_tree::visible(r, window)?,
            None => false,
        };
        windows.push((entry, visible));
    }
    Ok((windows, peace_shown(r, image)?))
}

/// The last answer of `list` and the print it was made for (with the game's identity): while no event
/// window opens, closes or shows and the peace screen stays as it was, the answer is the same and is
/// served without walking the windows' texts and options again (the picture asks it every game hour).
static LISTED: std::sync::Mutex<Option<(String, PopupPrint, Value)>> = std::sync::Mutex::new(None);

pub(super) fn list(process: &dyn Process) -> Result<Value> {
    if process.string_abi() == crate::memory::StringAbi::Msvc {
        // A popup can be reused for a different event. Read the actual text on both
        // sides of the snapshot instead of caching by window address or loading scripts.
        let open = read(process, open_events)?;
        if read(process, open_events)? != open {
            return Err(Error::new(
                "torn_read",
                "The event windows changed during the read.",
            ));
        }
        let events: Vec<_> = open
            .into_iter()
            .map(|e| {
                json!({
                    "event":e.id, "title":e.title, "description":e.description, "options":e.options
                })
            })
            .collect();
        return Ok(json!({"events":events}));
    }
    let who = format!("{:?}", process.identity());
    let print = read(process, popup_print)?;
    if let Some((w, p, v)) = LISTED.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *w == who && *p == print {
            return Ok(v.clone());
        }
    }
    let answer = list_read(process)?;
    // kept only when the print still holds after the read (a window that opened during it is read next time)
    if read(process, popup_print)? == print {
        *LISTED.lock().unwrap_or_else(|e| e.into_inner()) = Some((who, print, answer.clone()));
    }
    Ok(answer)
}

fn list_read(process: &dyn Process) -> Result<Value> {
    let open = read(process, open_events)?;
    let peace = read(process, peace_shown)?;
    let last = open.len().saturating_sub(1);
    // The content folder (install, or the merged mod layer) names each shown option the way
    // the event script does; without it the names are simply unknown.
    let content = process
        .identity()
        .and_then(|i| super::game_content(&i.exe).ok())
        .map(|found| found.content);
    let keys = |e: &Open| -> Vec<Option<String>> {
        match &content {
            Some(dir) => super::event_options::option_keys(dir, &e.id, &e.options),
            None => vec![None; e.options.len()],
        }
    };
    // what each shown option does by the game's scripts (crate::pick_value, the decisions' and
    // ideas' value model), so a choice is judged by value; null where its name is unknown
    let option_effects = |keys: &[Option<String>]| -> Vec<Value> {
        let Some(dir) = &content else {
            return vec![Value::Null; keys.len()];
        };
        let catalog = crate::script::cached(dir, "pick_values", crate::pick_value::load);
        keys.iter()
            .map(|k| {
                k.as_ref()
                    .and_then(|k| catalog.items.get(&format!("option:{k}")))
                    .map_or(Value::Null, crate::pick_value::item_json)
            })
            .collect()
    };
    Ok(
        json!({"peace_conference_open":peace,"events":open.iter().enumerate().map(|(i, e)| { let k = keys(e); json!({
        "event":e.id,"title":e.title,"description":e.description,"leader":e.leader,"options":e.options,"option_effects":option_effects(&k),"option_keys":k,"on_top":i == last,
        "answerable":e.centres.is_some() || e.scan.is_some(),"layout":e.layout,
        "option_points":e.centres.as_ref().map(|c| c.iter().map(|(x, y)| [x.round(), y.round()]).collect::<Vec<_>>())})}).collect::<Vec<_>>()}),
    )
}
/// The 0-based option of open event `event` that `wanted` names, from a `list` reply: the
/// option's script key (`option_keys`, e.g. "germany.14.a", or its last part "a"), its shown text
/// (case and surrounding spaces ignored), or a number written as text. Players pass the key the
/// events read shows (the index-only argument was refused 18 times in the runs); pure.
pub(super) fn option_index(listed: &Value, event: &str, wanted: &str) -> Result<usize> {
    let wanted = wanted.trim();
    let Some(open) = listed["events"]
        .as_array()
        .and_then(|a| a.iter().find(|e| e["event"] == event))
    else {
        return Err(Error::new(
            "invalid_target",
            format!("Event {event} is not open"),
        ));
    };
    let texts: Vec<&str> = open["options"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let keys: Vec<Option<&str>> = open["option_keys"]
        .as_array()
        .map(|a| a.iter().map(Value::as_str).collect())
        .unwrap_or_default();
    if let Ok(n) = wanted.parse::<usize>() {
        if n < texts.len().max(keys.len()) {
            return Ok(n);
        }
    }
    let short = |k: &str| k.rsplit('.').next().unwrap_or(k).to_string();
    let found = keys
        .iter()
        .position(|k| *k == Some(wanted))
        .or_else(|| {
            keys.iter()
                .position(|k| k.is_some_and(|k| short(k).eq_ignore_ascii_case(wanted)))
        })
        .or_else(|| {
            texts
                .iter()
                .position(|t| t.trim().eq_ignore_ascii_case(wanted))
        });
    found.filter(|i| *i < 8).ok_or_else(|| {
        Error::new(
            "invalid_arguments",
            format!(
                "Event {event} has no option {wanted:?}: give its 0-based index or one of the keys {:?} (texts {:?})",
                keys.iter().map(|k| k.unwrap_or("?")).collect::<Vec<_>>(),
                texts
            ),
        )
    })
}

/// The event drawn on top when it offers exactly one option (news events: "OK"-style
/// acknowledgements with nothing to decide).
pub(super) fn single_option_top(r: &Reader<'_>, image: u64) -> Result<Option<String>> {
    Ok(open_events(r, image)?
        .pop()
        .filter(|e| e.options.len() == 1)
        .map(|e| e.id))
}
/// Ids of the open events, in list order.
pub(super) fn open_ids(r: &Reader<'_>, image: u64) -> Result<Vec<String>> {
    Ok(open_events(r, image)?.into_iter().map(|e| e.id).collect())
}
/// the open window of event `id` for the in-process answer: the window object and how many options it
/// shows (the module's own walk with the game's option test must count the same). None when the event is not open or
/// its window is not on the list twice-free (two windows of one event id: the mouse path decides).
pub(super) fn window_of(process: &dyn Process, id: &str) -> Result<Option<(u64, usize)>> {
    let open = read(process, open_events)?;
    Ok(window_pick(&open, id))
}
fn window_pick(open: &[Open], id: &str) -> Option<(u64, usize)> {
    let mut it = open.iter().filter(|e| e.id == id);
    let first = it.next()?;
    if it.next().is_some() || first.options.is_empty() || first.options.len() > 8 {
        return None;
    }
    Some((first.window, first.options.len()))
}
/// live F19: the open windows that are another country's (id, recipient tag index): the game refuses its Save
/// while they are open, and the owner rule answers them neither by command nor by click.
pub(super) fn foreign_open(process: &dyn Process) -> Result<Vec<(String, i32)>> {
    read(process, |r, image| {
        let player = super::peace::player_tag_id(r, image)?;
        let mut out = Vec::new();
        for e in open_events(r, image)? {
            let recipient = r.i32(e.window + WINDOW_RECIPIENT).unwrap_or(0);
            if owner_refusal(recipient, player).is_some() {
                out.push((e.id, recipient));
            }
        }
        Ok(out)
    })
}

/// The error for open windows when some are another country's (pure): `foreign_event_open` names them, else None.
pub(super) fn foreign_blocker(open: &[String], foreign: &[(String, i32)]) -> Option<Error> {
    // own windows open too: those are answered first (events_open), then only the foreign ones are left
    if foreign.is_empty() || open.iter().any(|id| !foreign.iter().any(|(f, _)| f == id)) {
        return None;
    }
    let names: Vec<String> = foreign
        .iter()
        .map(|(id, r)| format!("{id} (recipient tag index {r})"))
        .collect();
    let own: Vec<&String> = open
        .iter()
        .filter(|id| !foreign.iter().any(|(f, _)| f == *id))
        .collect();
    Some(
        Error::new(
            "foreign_event_open",
            format!(
                "Another country's event window is open: {}. The game refuses Save and the clicks behind it while it \
                 is open; it is not the player's to answer (owner rule) and its window has no close control (only \
                 minimize). It appears when the console fires an event for another tag (event <id> <TAG>); in a test, \
                 fire such events for the player's own tag.",
                names.join(", ")
            ),
        )
        .with_data(serde_json::json!({"foreign": foreign.iter().map(|(id, r)| serde_json::json!({"event": id, "recipient": r})).collect::<Vec<_>>(), "own_open": own})),
    )
}

/// Whether event `id` is open.
pub(super) fn is_open(process: &dyn Process, id: &str) -> Result<bool> {
    Ok(read(process, open_events)?.iter().any(|e| e.id == id))
}

/// The event window's scope country (the recipient) as a tag index.
const WINDOW_RECIPIENT: u64 = 0x78;

/// The owner rule for a click (pure): another country's window is refused; a state-scoped one (recipient 0) or an
/// unreadable player is left to the click as before.
pub(super) fn owner_refusal(recipient: i32, player: i32) -> Option<Error> {
    (recipient > 0 && player > 0 && recipient != player).then(|| {
        Error::new(
            "not_own_event",
            format!(
                "this event window is another country's (recipient {recipient}, player {player}); it is not answered, by command or by click"
            ),
        )
    })
}

/// Choose option `option` (0-based) of the open event `id`.
pub(super) fn choose(
    process: &dyn Process,
    keys: &dyn GameInput,
    id: &str,
    option: usize,
) -> Result<()> {
    close_menu(process, keys)?;
    // A notice (a finished focus) can be drawn over the event window.
    let _ = super::ui::dismiss_notices(process, keys);
    let open = settled(process, "event window", open_events)?;
    if open.is_empty() {
        return Err(Error::new("invalid_target", "No event window is open"));
    }
    // The list order is not the screen's stacking order (i18b: the listed last
    // event lay under a later one, whose body took its clicks). Any open event may be answered;
    // only an option of another window on the same spot is refused, since that click could
    // answer the other event.
    let Some(at) = open.iter().position(|e| e.id == id) else {
        return Err(Error::new(
            "invalid_target",
            format!("Event {id} is not open"),
        ));
    };
    let top = &open[at];
    // live F14 under auto (w8/f14_choose_auto.json): another country's window (news.24 fired for ENG) was
    // answered by the click. The owner rule of the module applies here too, before any input: the window's scope
    // country (+0x78, the research notes, Q3; the module scans the same offset on 1.19.4.1, 1.20.0.0, 1.20.1.0).
    let owners = read(process, |r, image| {
        Ok((
            r.i32(top.window + WINDOW_RECIPIENT)?,
            super::peace::player_tag_id(r, image)?,
        ))
    })?;
    if let Some(e) = owner_refusal(owners.0, owners.1) {
        return Err(e);
    }
    // NO UNCHANGED RESEND (seat 304, live1206: news.32 refused 5 times and NSB_news.200
    // 8 times, each the same click resent every few seconds while the window stayed open 240 h):
    // after two refused clicks a window of one option, with only one-option windows open, is
    // answered by its own shortcut (Return); a method that failed rests on a growing wall-clock
    // wait instead of being sent again unchanged.
    let ids: Vec<String> = open.iter().map(|e| e.id.clone()).collect();
    let return_ok = option == 0 && open.iter().all(|e| e.options.len() == 1);
    let method = match answer_plan(id, option, return_ok, &ids, std::time::Instant::now()) {
        Method::Rest(left) => {
            return Err(Error::new(
                "answer_resting",
                format!(
                    "Event {id}: the last answers were refused unchanged ({}); the next try comes in {} s, not the same input again now",
                    tried(id),
                    left.as_secs()
                ),
            ))
        }
        m => m,
    };
    let result = match method {
        Method::Return => press_return(process, keys, top.event),
        _ => click_option(process, keys, &open, at, option),
    };
    answer_record(
        id,
        option,
        method,
        return_ok,
        &result,
        std::time::Instant::now(),
    );
    // a refusal that names another event over this one is no failure of this answer
    count_answer(
        id,
        result
            .as_ref()
            .map_or_else(|e| e.code != "input_readback_failed", |_| true),
    );
    if method == Method::Return {
        return result;
    }
    match result {
        Err(e) if e.code == "input_readback_failed" && open.len() > 1 => {
            // Still open with other windows up: one of them covers it. Windows with a single
            // option decide nothing; acknowledging them uncovers it, then one more try.
            let mut cleared = false;
            for other in open
                .iter()
                .rev()
                .filter(|o| o.event != top.event && o.options.len() == 1)
            {
                if !read(process, |r, i| {
                    Ok(open_events(r, i)?.iter().any(|x| x.event == top.event))
                })? {
                    return Ok(());
                }
                let now = settled(process, "event window", open_events)?;
                let Some(j) = now.iter().position(|x| x.event == other.event) else {
                    continue;
                };
                if click_option(process, keys, &now, j, 0).is_ok() {
                    cleared = true;
                }
            }
            let now = settled(process, "event window", open_events)?;
            let Some(j) = now.iter().position(|x| x.event == top.event) else {
                return Ok(());
            };
            if cleared {
                if let Ok(()) = click_option(process, keys, &now, j, option) {
                    return Ok(());
                }
            }
            // one choice window left open over it took the click: it lies over this one
            let choices: Vec<&Open> = now
                .iter()
                .filter(|x| x.event != top.event && x.options.len() > 1)
                .collect();
            if let [over] = choices.as_slice() {
                note_over(over.window, now[j].window);
            }
            let others: Vec<&str> = now
                .iter()
                .filter(|x| x.event != top.event)
                .map(|x| x.id.as_str())
                .collect();
            if others.is_empty() {
                return Err(e);
            }
            Err(Error::new(
                "event_covered",
                format!(
                    "Event {id} did not take the click; open over it: {} (answer one of those, then this one)",
                    others.join(", ")
                ),
            ))
        }
        other => other,
    }
}

/// How long an answered event's window may take to close: the answers that closed
/// took 69 ms at the median and 861 ms at most over pr9a, pr9b, s1pol, s2aw and p10a (38
/// answers); the 3 s stage wait cost 3 s on each of the 17 that did not (14 of them refused
/// anyway, 9 news windows clicked again).
const ANSWERED_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// Click option `option` of `open[at]` and wait until exactly that window closes.
fn click_option(
    process: &dyn Process,
    keys: &dyn GameInput,
    open: &[Open],
    at: usize,
    option: usize,
) -> Result<()> {
    let top = &open[at];
    // what a news window's scan found, for the failure's words (builder 284D)
    let mut scanned: Option<(f64, Vec<(f64, f64)>)> = None;
    let centres = match (&top.centres, top.scan) {
        (Some(c), _) => c.clone(),
        (None, Some((centre, half, from))) => {
            // The window fades in; capture again until its bars are drawn.
            let mut bands = Vec::new();
            let mut centre = centre;
            // captured every 125 ms (was 250 ms, 9 times) for the same 2.25 s: the
            // window's fade-in sets the wait, the poll only its rounding (pr9b: 5 polls, 1.25 s)
            for attempt in 0..18 {
                // A hovered or lit button is brighter and a window drawn beside
                // other panels may sit a little off the expected centre.
                let threshold = if attempt < 6 { 270 } else { 360 };
                let shift = [0.0, 25.0, -25.0][(attempt / 2) % 3];
                bands =
                    dark_bands_with(&keys.capture(GAME)?, centre + shift, half, from, threshold);
                if bands.len() >= top.options.len() {
                    centre += shift;
                    break;
                }
                crate::phase::sleep(std::time::Duration::from_millis(125));
            }
            let Some(chosen) = option_bands(&bands, top.options.len(), top.bottom) else {
                return Err(Error::new(
                    "gui_target_unavailable",
                    format!(
                        "News event options not found on screen: {} option(s), dark bars {bands:?} in the column at x {centre:.0} from y {from:.0} to the window's bottom {:?}",
                        top.options.len(),
                        top.bottom
                    ),
                ));
            };
            scanned = Some((centre, bands.clone()));
            chosen
                .iter()
                .map(|(a, b)| (centre, (a + b) / 2.0))
                .collect()
        }
        (None, None) => {
            return Err(Error::new(
                "capability_unavailable",
                "This event window layout is not reviewed",
            ))
        }
    };
    let &(x, y) = centres
        .get(option)
        .ok_or_else(|| Error::new("invalid_arguments", "No such event option"))?;
    let event = top.event;
    let solo = spot_sharers(open, at, (x, y))?;
    let others: Vec<u64> = open
        .iter()
        .filter(|e| e.event != event && !solo.contains(&e.event))
        .map(|e| e.event)
        .collect();
    let answered = |r: &crate::memory::Reader<'_>, i: u64| {
        let now = open_events(r, i)?;
        if others.iter().any(|o| !now.iter().any(|e| e.event == *o)) {
            return Err(Error::new(
                "input_readback_failed",
                "A different event window closed",
            ));
        }
        Ok(!now.iter().any(|e| e.event == event))
    };
    for _ in 0..solo.len() {
        keys.click(GAME, x, y)?;
        match wait_up_to(process, "event answered", ANSWERED_WAIT, answered) {
            Ok(()) => return Ok(()),
            Err(e) if e.code == "input_readback_failed" => {
                let now = read(process, open_events)?;
                let still = |id: u64| now.iter().any(|o| o.event == id);
                if !still(event) {
                    return Ok(());
                }
                // Send it again only when the click answered one of the one-option windows.
                if solo.iter().all(|&o| still(o)) {
                    return Err(e);
                }
            }
            Err(e) => return Err(e),
        }
    }
    keys.click(GAME, x, y)?;
    let out = match wait_up_to(process, "event answered", ANSWERED_WAIT, answered) {
        Ok(()) => Ok(()),
        // A news window still fading in can drop the first click (the plan loop's retry always
        // worked, live): click the same option once more while it is still open.
        Err(e) if e.code == "input_readback_failed" && top.layout != "EventWindow" => {
            if !read(process, |r, i| {
                Ok(open_events(r, i)?.iter().any(|x| x.event == event))
            })? {
                return Ok(());
            }
            keys.click(GAME, x, y)?;
            wait_up_to(process, "event answered", ANSWERED_WAIT, answered)
        }
        Err(e) => Err(e),
    };
    // builder 284D (pr9b: news.32 and news.22 refused 'event answered: expected game change not
    // observed' 5-7 times each, open 8-13 days): the failure names where it clicked and what the
    // scan saw, so the live engineer can tell a wrong bar from a window that takes no click
    out.map_err(|e| {
        let seen = scanned.as_ref().map_or(String::new(), |(c, b)| {
            format!("; the scan's column x {c:.0} found dark bars {b:?}")
        });
        Error::new(
            e.code,
            format!(
                "{}; clicked ({x:.0}, {y:.0}) for option {option} of {} ({}, window bottom {:?}){seen}",
                e.message, top.id, top.layout, top.bottom
            ),
        )
    })
}

/// The option bars among the dark bars a scan found (top to bottom): the options sit at the
/// bottom of the window, under a description and picture of any height, so with the window's
/// bottom edge known they are the last `count` bars above it (a bar past it is the map or the
/// interface under the window). With the edge unknown, the first `count` bars below the scan's
/// start: bars further down may be anything under the window (w10f: the commanders' row at
/// 984-1006 under lar_operative_event.6, taken as its option by the last-bar rule). None when
/// fewer bars than options lie inside. Pure.
fn option_bands(
    bands: &[(f64, f64)],
    count: usize,
    bottom: Option<f64>,
) -> Option<Vec<(f64, f64)>> {
    let Some(edge) = bottom else {
        return (count > 0 && bands.len() >= count).then(|| bands[..count].to_vec());
    };
    let inside: Vec<(f64, f64)> = bands
        .iter()
        .copied()
        .filter(|(_, b)| *b <= edge + 2.0)
        .collect();
    (count > 0 && inside.len() >= count).then(|| inside[inside.len() - count..].to_vec())
}

/// How an event answer is made (seat 304): the option's click, the window's own Return, or no
/// input now (the method failed and rests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Click,
    Return,
    Rest(std::time::Duration),
}

/// Refused answers per open event: (event, option, refused clicks, refused Returns, rests taken,
/// no input before).
type Tries = (String, usize, u32, u32, u32, Option<std::time::Instant>);
static TRIES: std::sync::Mutex<Vec<Tries>> = std::sync::Mutex::new(Vec::new());
/// The first rest after a method failed; doubled at every rest, at most REST_MAX.
const REST_FIRST: std::time::Duration = std::time::Duration::from_secs(30);
const REST_MAX: std::time::Duration = std::time::Duration::from_secs(480);

/// The method for this answer: a click until two clicks were refused, then Return when it is safe
/// (`return_ok`: option 0 and every open window has one option, so Return can only acknowledge a
/// window with nothing to decide), then a rest. After a rest one click and Return again, the next
/// rest twice as long. Events no longer open (`open`) are forgotten. Pure but for the table.
fn answer_plan(
    id: &str,
    option: usize,
    return_ok: bool,
    open: &[String],
    now: std::time::Instant,
) -> Method {
    let mut t = TRIES.lock().unwrap_or_else(|e| e.into_inner());
    t.retain(|r| open.contains(&r.0));
    let Some(r) = t.iter().find(|r| r.0 == id && r.1 == option) else {
        return Method::Click;
    };
    if let Some(until) = r.5.filter(|u| now < *u) {
        return Method::Rest(until - now);
    }
    if r.2 < 2 {
        Method::Click
    } else if return_ok && r.3 < 1 {
        Method::Return
    } else {
        Method::Click
    }
}

/// Note the outcome of one answer: success forgets the event; a refusal counts its method and,
/// once the click (twice) and Return (when it was possible) failed, starts the next rest.
fn answer_record(
    id: &str,
    option: usize,
    method: Method,
    return_ok: bool,
    result: &Result<()>,
    now: std::time::Instant,
) {
    let mut t = TRIES.lock().unwrap_or_else(|e| e.into_inner());
    if result.is_ok() {
        t.retain(|r| r.0 != id);
        return;
    }
    // only a refused input counts: a refusal before input (no window, bad option) changes nothing
    if !matches!(result, Err(e) if e.code == "input_readback_failed" || e.code == "event_covered") {
        return;
    }
    let at = match t.iter().position(|r| r.0 == id && r.1 == option) {
        Some(i) => i,
        None => {
            t.push((id.to_string(), option, 0, 0, 0, None));
            t.len() - 1
        }
    };
    let r = &mut t[at];
    match method {
        Method::Return => r.3 += 1,
        _ => r.2 += 1,
    }
    // two refused clicks and, when it was possible, a refused Return: rest, then one click and
    // Return again, each rest twice as long
    if r.2 >= 2 && !(return_ok && r.3 == 0) {
        let rest = REST_FIRST
            .checked_mul(1u32 << r.4.min(4))
            .unwrap_or(REST_MAX)
            .min(REST_MAX);
        r.5 = Some(now + rest);
        r.4 += 1;
        r.2 = 1;
        r.3 = 0;
    }
}

/// What was tried for `id`, for the refusal's words.
fn tried(id: &str) -> String {
    let t = TRIES.lock().unwrap_or_else(|e| e.into_inner());
    t.iter()
        .find(|r| r.0 == id)
        .map_or_else(String::new, |r| format!("{} rest(s) taken", r.4))
}

/// Answer the one-option window on top by its own shortcut and wait until `event` closes.
fn press_return(process: &dyn Process, keys: &dyn GameInput, event: u64) -> Result<()> {
    keys.press(crate::platform::game_input::Key::Return)?;
    wait_up_to(process, "event answered (Return)", ANSWERED_WAIT, |r, i| {
        Ok(!open_events(r, i)?.iter().any(|e| e.event == event))
    })
    .map_err(|e| {
        Error::new(
            e.code,
            format!(
                "{}; pressed Return on a stack of one-option windows",
                e.message
            ),
        )
    })
}

/// ONE UNANSWERABLE EVENT NEVER REFUSES EVERY OTHER ORDER (builder 284I, w10f 1940.05-07:
/// lar_operative_event.6 refused its answer 8 times and 'events_open' refused every other
/// input order for 74 game days, op_france's attacks and the trains included): the failed
/// answers of each open event, counted here; reset by an answer that holds.
static FAILED_ANSWERS: std::sync::Mutex<Vec<(String, u32)>> = std::sync::Mutex::new(Vec::new());
/// Failed answers after which an open event no longer holds other orders back.
pub(super) const UNANSWERABLE_AFTER: u32 = 3;

fn count_answer(id: &str, ok: bool) {
    let mut failed = FAILED_ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    failed.retain(|(k, _)| k != id || !ok);
    if !ok {
        match failed.iter_mut().find(|(k, _)| k == id) {
            Some((_, n)) => *n += 1,
            None => failed.push((id.to_string(), 1)),
        }
    }
}

/// The open events whose answer failed UNANSWERABLE_AFTER times or more, with the count (the
/// counts of events no longer open are forgotten, so one that opens again starts afresh).
pub(super) fn unanswerable(open: &[String]) -> Vec<(String, u32)> {
    let mut failed = FAILED_ANSWERS.lock().unwrap_or_else(|e| e.into_inner());
    failed.retain(|(k, _)| open.contains(k));
    failed
        .iter()
        .filter(|(_, n)| *n >= UNANSWERABLE_AFTER)
        .cloned()
        .collect()
}

/// STACKING OF EVENT WINDOWS (film179 1938.01.05-18: GER_inner_circle.01 opened
/// at 01h, AUS_political_events.59 at 14h on the same spot; each answer was refused naming the
/// other, "answer GER first" / "answer AUS first", 7 times over 13 game days while both stayed
/// open and held the lanes). The list order is not the stacking order (i18b), but a window
/// opened later lies over an earlier one (i18b: the listed last lay under a later one; film179:
/// the click on GER's fourth option was taken by AUS, opened later). Kept per window object:
/// the read in which each was first seen, and the pairs a refused click proved (over, under).
static SEEN: std::sync::Mutex<(u64, Vec<(u64, u64)>)> = std::sync::Mutex::new((0, Vec::new()));
static OVER: std::sync::Mutex<Vec<(u64, u64)>> = std::sync::Mutex::new(Vec::new());

/// A read of the open windows: the new ones are stamped with this read's number, the closed
/// ones forgotten.
fn note_seen(open: &[Open]) {
    let Ok(mut seen) = SEEN.lock() else {
        return;
    };
    seen.0 += 1;
    let read = seen.0;
    seen.1.retain(|(w, _)| open.iter().any(|o| o.window == *w));
    for o in open {
        if !seen.1.iter().any(|(w, _)| *w == o.window) {
            seen.1.push((o.window, read));
        }
    }
    drop(seen);
    if let Ok(mut over) = OVER.lock() {
        over.retain(|(a, b)| {
            open.iter().any(|o| o.window == *a) && open.iter().any(|o| o.window == *b)
        });
    }
}

/// A click on window `under` was not taken while `over` stayed open over it.
fn note_over(over: u64, under: u64) {
    if let Ok(mut pairs) = OVER.lock() {
        pairs.retain(|(a, b)| !(*a == under && *b == over));
        if !pairs.contains(&(over, under)) {
            pairs.push((over, under));
        }
    }
}

/// Whether window `under` lies below window `over`: a refused click proved it, else `under` was
/// first seen in an earlier read than `over` (opened before it). Unknown (seen in the same
/// read): false.
fn lies_under(under: u64, over: u64) -> bool {
    if let Ok(pairs) = OVER.lock() {
        if pairs.contains(&(over, under)) {
            return true;
        }
        if pairs.contains(&(under, over)) {
            return false;
        }
    }
    let Ok(seen) = SEEN.lock() else {
        return false;
    };
    let at = |w: u64| seen.1.iter().find(|(x, _)| *x == w).map(|(_, r)| *r);
    matches!((at(under), at(over)), (Some(a), Some(b)) if a < b)
}

/// The other windows with an option on the spot `at` of `open[at]`. A window with one option
/// decides nothing: when it lies on the spot, the click may answer it instead and is sent again
/// (o1j: a one-option window on the very spot of the MEFO event's first option
/// refused every answer for two weeks of war). A window with a choice on the spot is refused.
fn spot_sharers(open: &[Open], at: usize, spot: (f64, f64)) -> Result<Vec<u64>> {
    let top = &open[at];
    let mut solo = Vec::new();
    for e in open.iter().filter(|e| e.event != top.event) {
        if !e.centres.iter().flatten().any(|&c| same_spot(spot, c)) {
            continue;
        }
        // a window lying under this one cannot take its click: this one's button is on top
        if e.options.len() != 1 && lies_under(e.window, top.window) {
            continue;
        }
        if e.options.len() != 1 {
            return Err(Error::new(
                "event_covered",
                format!(
                    "An option of {} lies on the same spot as this option of {}; answer {} first",
                    e.id, top.id, e.id
                ),
            ));
        }
        solo.push(e.event);
    }
    Ok(solo)
}

/// Two option buttons whose click points this close could be one button on screen (an
/// option bar is about 350 x 40 px at 1080p).
fn same_spot(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 175.0 && (a.1 - b.1).abs() < 24.0
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_foreign_window_that_blocks_the_save_is_named_as_such() {
        // live F19 (w8/l1_save.json): news.24 of ENG kept the save refused as "answer the open events"
        let open = vec!["news.24".to_string(), "germany_mefo_bills.1".to_string()];
        // own events open too: answer them first (events_open), nothing foreign said yet
        assert!(super::foreign_blocker(&open, &[("news.24".into(), 2)]).is_none());
        let left = vec!["news.24".to_string()];
        let e = super::foreign_blocker(&left, &[("news.24".into(), 2)]).unwrap();
        assert_eq!(e.code, "foreign_event_open");
        let d = e.data.unwrap();
        assert_eq!(d["foreign"][0]["event"], "news.24");
        assert_eq!(d["own_open"], serde_json::json!([]));
        assert!(super::foreign_blocker(&left, &[]).is_none());
    }

    #[test]
    fn another_countrys_window_is_never_clicked() {
        // live F14 under auto: news.24 for ENG (recipient 2, player 1) answered by the click
        assert_eq!(super::owner_refusal(2, 1).unwrap().code, "not_own_event");
        assert!(super::owner_refusal(1, 1).is_none());
        assert!(super::owner_refusal(0, 1).is_none());
        assert!(super::owner_refusal(2, 0).is_none());
    }

    use super::*;
    use crate::memory::StringAbi;

    #[test]
    fn windows_popup_uses_the_secondary_interface_and_container_visibility() {
        // The popup list holds an interface, whereas the root is the complete object.
        // Bit 2 is also set on hidden containers. A visible one must read its event.
        const IMAGE: u64 = 0x0001_4000_0000;
        struct Popup(u8);
        impl crate::memory::ReadMemory for Popup {
            fn string_abi(&self) -> StringAbi {
                StringAbi::Msvc
            }
            fn read(&self, address: u64, len: usize) -> Result<Vec<u8>> {
                let ptr: u64 = match address {
                    a if a == IMAGE + 0x36f4660 => 0x10000,
                    0x10510 => 0x20000,
                    0x20d48 => {
                        assert_eq!(len, 16);
                        return Ok(
                            [0x30000_u64.to_le_bytes(), 0x1_0000_0001_u64.to_le_bytes()].concat()
                        );
                    }
                    0x30000 => 0x40028,
                    0x40028 => IMAGE + 0x2df1480,
                    0x40050 => 0x50000,
                    0x50000 => IMAGE + 0x2ede920,
                    0x50030 => IMAGE + 0x2edeb98,
                    0x500a5 => return Ok(vec![self.0]),
                    0x40068 => return Err(Error::new("event_read", "The event is requested")),
                    _ => panic!("unexpected Windows read at {address:x}"),
                };
                assert_eq!(len, 8);
                Ok(ptr.to_le_bytes().to_vec())
            }
        }
        assert!(open_events(&Reader::new(&Popup(4)), IMAGE)
            .unwrap()
            .is_empty());
        assert_eq!(
            open_events(&Reader::new(&Popup(8)), IMAGE)
                .unwrap_err()
                .code,
            "event_read"
        );
    }

    #[test]
    fn windows_event_text_distinguishes_empty_missing_and_unreadable() {
        struct Widget;
        impl crate::memory::ReadMemory for Widget {
            fn string_abi(&self) -> StringAbi {
                StringAbi::Msvc
            }
            fn read(&self, address: u64, len: usize) -> Result<Vec<u8>> {
                assert_eq!(len, 32);
                let mut header = vec![0; len];
                let (size, capacity): (u64, u64) = match address {
                    0x10000 => (4097, 4097),
                    0x11000 => {
                        header[0] = 0xff;
                        (1, 15)
                    }
                    0x12000 => (0, 15),
                    _ => panic!("unexpected text read"),
                };
                header[16..24].copy_from_slice(&size.to_le_bytes());
                header[24..32].copy_from_slice(&capacity.to_le_bytes());
                Ok(header)
            }
        }
        let r = Reader::new(&Widget);
        assert_eq!(
            event_text(&r, Some(0x10000), 0, "Description", 4096)
                .unwrap_err()
                .code,
            "invalid_string"
        );
        for field in ["Title", "Description", "Name"] {
            assert_eq!(
                event_text(&r, None, 0, field, 256).unwrap_err().code,
                "unsupported_field"
            );
            assert_eq!(
                event_text(&r, Some(0x11000), 0, field, 256)
                    .unwrap_err()
                    .code,
                "invalid_string"
            );
            assert_eq!(event_text(&r, Some(0x12000), 0, field, 256).unwrap(), "");
        }
    }

    fn refused() -> Result<()> {
        Err(Error::new(
            "input_readback_failed",
            "event answered: expected game change not observed",
        ))
    }

    /// live1206 (mcp.stderr): news.32, one option, alone on screen, refused 5 times
    /// 'clicked (908, 959) for option 0 of news.32 (EventWindow_News, window bottom None)', each the
    /// same click again. Now: two clicks, then Return, then a rest; never a third identical click
    /// at once.
    #[test]
    fn news_32_refused_twice_is_answered_by_return_then_rests() {
        let id = "news.32";
        let open = vec![id.to_string()];
        let t0 = std::time::Instant::now();
        let mut sent = Vec::new();
        for k in 0..5u64 {
            let now = t0 + std::time::Duration::from_millis(6000 * k);
            let m = answer_plan(id, 0, true, &open, now);
            sent.push(m);
            if !matches!(m, Method::Rest(_)) {
                answer_record(id, 0, m, true, &refused(), now);
            }
        }
        assert_eq!(sent[0], Method::Click);
        assert_eq!(sent[1], Method::Click);
        assert_eq!(sent[2], Method::Return);
        assert!(matches!(sent[3], Method::Rest(_)) && matches!(sent[4], Method::Rest(_)));
        // after the rest: one click, then Return again, then a rest twice as long
        let later = t0 + REST_FIRST + std::time::Duration::from_secs(20);
        assert_eq!(answer_plan(id, 0, true, &open, later), Method::Click);
        answer_record(id, 0, Method::Click, true, &refused(), later);
        assert_eq!(answer_plan(id, 0, true, &open, later), Method::Return);
        answer_record(id, 0, Method::Return, true, &refused(), later);
        match answer_plan(id, 0, true, &open, later) {
            Method::Rest(left) => assert!(left > REST_FIRST && left <= REST_FIRST * 2),
            m => panic!("expected a longer rest, got {m:?}"),
        }
        // an answer that holds forgets it
        answer_record(id, 0, Method::Click, true, &Ok(()), later);
        assert_eq!(answer_plan(id, 0, true, &open, later), Method::Click);
    }

    /// live1206: NSB_news.200 refused 8 times (game-actions.jsonl NotApplied x8) while a choice
    /// window (germany.22, stacked with news.19 for 312 h) could be on top: Return is not safe
    /// there (it would take the choice window's first option), so after two refused clicks the
    /// answer rests and the rests grow; at most 2 clicks a rest, never 8 unchanged in a row.
    #[test]
    fn nsb_news_200_under_a_choice_window_rests_without_return() {
        let id = "NSB_news.200";
        let open = vec![id.to_string(), "germany.22".to_string()];
        let t0 = std::time::Instant::now();
        let mut clicks_before_first_rest = 0;
        let mut now = t0;
        loop {
            match answer_plan(id, 0, false, &open, now) {
                Method::Click => {
                    clicks_before_first_rest += 1;
                    answer_record(id, 0, Method::Click, false, &refused(), now);
                }
                Method::Return => panic!("Return with a choice window open"),
                Method::Rest(_) => break,
            }
            now += std::time::Duration::from_secs(6);
        }
        assert_eq!(clicks_before_first_rest, 2);
        let mut rests = Vec::new();
        for _ in 0..3 {
            let Method::Rest(left) = answer_plan(id, 0, false, &open, now) else {
                panic!("expected a rest")
            };
            rests.push(left);
            now += left;
            assert_eq!(answer_plan(id, 0, false, &open, now), Method::Click);
            answer_record(id, 0, Method::Click, false, &refused(), now);
        }
        assert!(rests[1] > rests[0] && rests[2] > rests[1], "{rests:?}");
        // a closed event is forgotten
        assert_eq!(
            answer_plan(id, 0, false, &["germany.22".into()], now),
            Method::Click
        );
    }

    /// A refusal before any input (an option the event does not have) is no refused method.
    #[test]
    fn a_refusal_before_input_counts_nothing() {
        let id = "germany.55";
        let open = vec![id.to_string()];
        let now = std::time::Instant::now();
        for _ in 0..3 {
            answer_record(
                id,
                1,
                Method::Click,
                false,
                &Err(Error::new("invalid_arguments", "no option")),
                now,
            );
        }
        assert_eq!(answer_plan(id, 1, false, &open, now), Method::Click);
    }
    #[test]
    fn missing_peace_window_read_does_not_authorize_plan_progress() {
        struct MissingPeace;
        impl crate::memory::ReadMemory for MissingPeace {
            fn string_abi(&self) -> StringAbi {
                StringAbi::LibCxx
            }
            fn read(&self, address: u64, len: usize) -> Result<Vec<u8>> {
                match (address, len) {
                    (0x372afc0, 8) => Ok(0x100000u64.to_le_bytes().to_vec()),
                    (0x1004c0, 8) => Ok(0x110000u64.to_le_bytes().to_vec()),
                    (0x110a70, 16) => Ok(vec![0; 16]),
                    _ => Err(Error::new(
                        "fixture_missing_peace",
                        "Peace view unavailable",
                    )),
                }
            }
        }
        impl Process for MissingPeace {
            fn check(&self) -> Result<()> {
                Ok(())
            }
            fn image_base(&self) -> u64 {
                0
            }
        }
        assert!(read(&MissingPeace, open_events).unwrap().is_empty());
        assert_eq!(
            list(&MissingPeace).unwrap_err().code,
            "fixture_missing_peace"
        );
    }

    fn window(event: u64, id: &str, centres: &[(f64, f64)]) -> Open {
        Open {
            event,
            window: event + 1,
            id: id.into(),
            title: String::new(),
            description: String::new(),
            leader: None,
            options: centres.iter().map(|_| "o".to_string()).collect(),
            centres: Some(centres.to_vec()),
            scan: None,
            bottom: None,
            layout: "EventWindow".into(),
        }
    }

    #[test]
    fn the_in_process_answer_names_one_window_of_the_event() {
        let a = window(0x10, "a.1", &[(1.0, 1.0), (2.0, 2.0)]);
        let b = window(0x20, "b.1", &[(1.0, 1.0)]);
        assert_eq!(window_pick(&[a.clone(), b.clone()], "a.1"), Some((0x11, 2)));
        assert_eq!(window_pick(&[a.clone(), b.clone()], "c.1"), None);
        // two windows of one id: which one the agent means is unknown, the mouse path decides
        assert_eq!(window_pick(&[a.clone(), a], "a.1"), None);
    }

    #[test]
    fn a_one_option_window_on_the_spot_does_not_block_the_answer() {
        // o1j: news (one option) and MEFO (two) open on the same spot
        let open = vec![
            window(1, "mtg_netherlands.66", &[(1043.0, 474.0)]),
            window(
                2,
                "germany_mefo_bills.1",
                &[(1043.0, 474.0), (1043.0, 521.0)],
            ),
        ];
        assert_eq!(spot_sharers(&open, 1, (1043.0, 474.0)).unwrap(), vec![1]);
        assert!(spot_sharers(&open, 1, (1043.0, 521.0)).unwrap().is_empty());
        // the one-option window's click could answer MEFO: refused, answer MEFO first
        let e = spot_sharers(&open, 0, (1043.0, 474.0)).unwrap_err();
        assert_eq!(e.code, "event_covered");
        assert!(e.message.contains("germany_mefo_bills.1"));
    }

    #[test]
    fn two_choice_windows_on_one_spot_the_one_opened_later_is_answered() {
        // film179 1938.01: GER_inner_circle.01 (four options) opened, then
        // AUS_political_events.59 (two) on the same spot; each refused naming the other
        let ger = window(
            0x7100,
            "GER_inner_circle.01",
            &[
                (1043.0, 474.0),
                (1043.0, 521.0),
                (1043.0, 568.0),
                (1043.0, 615.0),
            ],
        );
        let aus = window(
            0x7200,
            "AUS_political_events.59",
            &[(1043.0, 474.0), (1043.0, 521.0)],
        );
        note_seen(std::slice::from_ref(&ger));
        let open = vec![ger.clone(), aus.clone()];
        note_seen(&open);
        // AUS, opened later, lies on top: its answer goes; GER's stays refused, naming AUS
        assert!(spot_sharers(&open, 1, (1043.0, 521.0)).unwrap().is_empty());
        let e = spot_sharers(&open, 0, (1043.0, 474.0)).unwrap_err();
        assert!(
            e.message.contains("AUS_political_events.59"),
            "{}",
            e.message
        );
        // a refused click that proves the other order wins over the opening order
        note_over(ger.window, aus.window);
        assert!(spot_sharers(&open, 0, (1043.0, 474.0)).unwrap().is_empty());
        assert!(spot_sharers(&open, 1, (1043.0, 521.0)).is_err());
        // seen in the same read: the order is unknown, both refused as before
        let a = window(0x7300, "x.1", &[(1043.0, 474.0), (1043.0, 521.0)]);
        let b = window(0x7400, "y.1", &[(1043.0, 474.0), (1043.0, 521.0)]);
        let both = vec![a, b];
        note_seen(&both);
        assert!(spot_sharers(&both, 0, (1043.0, 474.0)).is_err());
        assert!(spot_sharers(&both, 1, (1043.0, 474.0)).is_err());
    }

    #[test]
    fn cascaded_event_windows_do_not_share_an_option_spot() {
        // i18b: two plain event windows cascaded 74 px apart; their options are distinct
        assert!(!same_spot((1043.0, 474.0), (1043.0, 548.0)));
        assert!(same_spot((1043.0, 474.0), (1050.0, 480.0)));
        assert!(!same_spot((600.0, 474.0), (1043.0, 474.0)));
    }

    #[test]
    fn pr9b_replayed_a_news_option_is_the_last_bar_inside_its_window() {
        // pr9b: news.32 (1939.03.18-31) and news.22 (05.12-25) refused every answer: the click
        // went to the first dark bar under the picture; the option bar is the window's last one
        let bands = [(560.0, 590.0), (738.0, 776.0), (900.0, 940.0)];
        // the third bar lies below the window's bottom (the map): the option is the second
        assert_eq!(
            option_bands(&bands, 1, Some(800.0)),
            Some(vec![(738.0, 776.0)])
        );
        // two options: the last two inside
        assert_eq!(
            option_bands(&bands, 2, Some(800.0)),
            Some(vec![(560.0, 590.0), (738.0, 776.0)])
        );
        // fewer bars inside than options: no click
        assert_eq!(option_bands(&bands[2..], 1, Some(800.0)), None);
        // the bottom unknown: the first bar under the scan's start, not the last
        assert_eq!(option_bands(&bands, 1, None), Some(vec![(560.0, 590.0)]));
    }
    #[test]
    fn w10f_replayed_the_operative_option_is_not_the_commanders_row_under_the_window() {
        // w10f 1940.05.06-07.14: 'clicked (918, 995) for option 0 of lar_operative_event.6
        // (EventWindow_Operative, window bottom None); the scan's column x 918 found dark bars
        // [(712.0, 750.0), (936.0, 970.0), (984.0, 1006.0)]' 8 times; the option stood at 712-750
        // (the window seen on r4live/cam at 1940.05.04; a later read of the same layout gave the
        // option point (918, 730))
        let bands = [(712.0, 750.0), (936.0, 970.0), (984.0, 1006.0)];
        let pick = |bottom| option_bands(&bands, 1, bottom).map(|b| (b[0].0 + b[0].1) / 2.0);
        assert_eq!(pick(None), Some(731.0));
        // the window's Background bottom (window top 230 + 521 in eventwindow.gui)
        assert_eq!(pick(Some(751.0)), Some(731.0));
        let bars = [(712.0, 750.0), (980.0, 1006.0)];
        assert_eq!(option_bands(&bars, 1, None), Some(vec![(712.0, 750.0)]));
    }
    #[test]
    fn an_event_whose_answer_failed_three_times_is_named_unanswerable_until_it_closes() {
        let id = "lar_operative_event.6#test";
        let open = vec![id.to_string()];
        for _ in 0..2 {
            count_answer(id, false);
        }
        assert!(unanswerable(&open).is_empty());
        count_answer(id, false);
        assert_eq!(unanswerable(&open), vec![(id.to_string(), 3)]);
        // closed (by the game's timeout): forgotten; opened again it starts afresh
        assert!(unanswerable(&[]).is_empty());
        count_answer(id, false);
        assert!(unanswerable(&open).is_empty());
        // an answer that holds resets it
        count_answer(id, false);
        count_answer(id, false);
        count_answer(id, true);
        assert!(unanswerable(&open).is_empty());
    }
    #[test]
    fn news_option_bars_are_found_below_the_text() {
        let (width, height) = (1920usize, 1080usize);
        let mut data = vec![200u8; width * height * 4];
        let mut paint = |y0: usize, y1: usize, x0: usize, x1: usize| {
            for y in y0..y1 {
                for x in x0..x1 {
                    let o = (y * width + x) * 4;
                    data[o..o + 3].copy_from_slice(&[30, 30, 30]);
                }
            }
        };
        paint(612, 614, 790, 820); // a line of text
        paint(738, 777, 760, 1110); // the option bar
        paint(797, 800, 700, 1200); // the window's bottom edge
        let capture = Capture {
            width,
            height,
            stride: width * 4,
            scale: 1.0,
            data,
        };
        let bands = dark_bands(&capture, 908.0, 120.0, 494.0);
        assert_eq!(bands.len(), 1);
        assert!((bands[0].0 - 738.0).abs() <= 2.0 && (bands[0].1 - 776.0).abs() <= 2.0);
    }
}

/// Probe-only: the top event window's widget tree (path, rect, shown, text of text boxes),
/// child windows and grid items included.
pub(super) fn debug_event(process: &dyn Process) -> Result<Value> {
    read(process, |r, image| {
        let u = ui(r)?;
        let idler = r.u64(image + game::layout(r).idler_global)?;
        let gui = r.u64(idler + u.gui)?;
        let (_, data, count) = r.array_header(gui + u.popups)?;
        let mut window = None;
        for index in 0..count.min(32) as u64 {
            let entry = r.u64(data + index * 8)?;
            if r.u64(entry)? != image + u.event_window_vtable {
                continue;
            }
            let root = r.u64(entry + u.root)?;
            if let Some(w) = gui_tree::container(r, base_of(r, image, root)?, image)? {
                if gui_tree::visible(r, w)? {
                    window = Some(w);
                }
            }
        }
        let Some(window) = window else {
            return Ok(json!({"open": false}));
        };
        let mut out = Vec::new();
        let mut stack = vec![(window, 0u32, String::new())];
        while let Some((obj, depth, path)) = stack.pop() {
            for child in gui_tree::children(r, obj)? {
                let name = gui_tree::name(r, child, image)?.unwrap_or_default();
                let p = format!("{path}/{name}");
                let rect = gui_tree::rect_unclipped(r, image, child, GAME)
                    .map(|x| [x.x, x.y, x.w, x.h])
                    .ok();
                let text = if ["Title", "Description", "Name", "leader_fullname"]
                    .contains(&name.as_str())
                {
                    r.string_bounded(child + u.text, 4000).ok()
                } else {
                    None
                };
                out.push(json!({"path": p, "rect": rect, "shown": gui_tree::shown(r, child).unwrap_or(false),
                    "state": gui_tree::button_state(r, child).ok(), "text": text}));
                if depth < 8 {
                    if let Ok(Some(inner)) = gui_tree::container(r, child, image) {
                        stack.push((inner, depth + 1, p.clone()));
                    }
                    if name == "options_grid" {
                        if let Ok((_, items, n)) = r.array_header(child + u.grid_items) {
                            for i in 0..n.min(8) as u64 {
                                let item = r.u64(items + i * 8)?;
                                let entry = r.u64(item + u.item_container)?;
                                if let Ok(Some(frame)) =
                                    gui_tree::container(r, base_of(r, image, entry)?, image)
                                {
                                    let base = base_of(r, image, entry)?;
                                    let rect = gui_tree::rect_unclipped(r, image, base, GAME)
                                        .map(|x| [x.x, x.y, x.w, x.h])
                                        .ok();
                                    out.push(json!({"path": format!("{p}/item{i}"), "rect": rect}));
                                    stack.push((frame, depth + 1, format!("{p}/item{i}")));
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(json!({"open": true, "widgets": out}))
    })
}

/// Event text without the game's markup: colour codes (`§Y` ... `§!`), icon tags (`£name£`)
/// and control characters other than line breaks.
pub(super) fn plain_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '§' => {
                chars.next();
            }
            '£' => {
                for d in chars.by_ref() {
                    if d == '£' || d == ' ' {
                        break;
                    }
                }
            }
            '\n' => out.push('\n'),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    // a removed icon tag leaves two spaces
    while out.contains("  ") {
        out = out.replace("  ", " ");
    }
    out.trim().to_string()
}

#[cfg(test)]
mod text_tests {
    #[test]
    fn grid_transform_gives_option_centres_on_screen() {
        // Live leader event: grid at (793, 596), slots 300 x 47.
        let c = super::grid_layout(793.0, 596.0, 300, 47, 2).unwrap();
        assert_eq!(c, vec![(943.0, 619.5), (943.0, 666.5)]);
        assert!(super::grid_layout(0.0, -5.0, 300, 47, 2).is_none());
        assert!(super::grid_layout(793.0, 1070.0, 300, 47, 2).is_none());
        assert!(super::grid_layout(f64::NAN, 5.0, 300, 47, 1).is_none());
    }
    #[test]
    fn markup_is_removed_and_words_kept() {
        assert_eq!(
            super::plain_text("The §Ylast§! stand at £army_experience£ Wello.\nNow."),
            "The last stand at Wello.\nNow."
        );
    }

    #[test]
    fn an_option_is_found_by_its_key_its_letter_its_text_or_its_number() {
        let listed = serde_json::json!({"events": [{"event": "germany.14",
            "options": ["Honour the treaty", "Demand more"],
            "option_keys": ["germany.14.a", "germany.14.b"]}]});
        assert_eq!(
            super::option_index(&listed, "germany.14", "germany.14.b").unwrap(),
            1
        );
        assert_eq!(super::option_index(&listed, "germany.14", "a").unwrap(), 0);
        assert_eq!(
            super::option_index(&listed, "germany.14", " demand more ").unwrap(),
            1
        );
        assert_eq!(super::option_index(&listed, "germany.14", "1").unwrap(), 1);
        let e = super::option_index(&listed, "germany.14", "germany.14.c").unwrap_err();
        assert_eq!(e.code, "invalid_arguments");
        assert!(e.to_string().contains("germany.14.a"), "{e}");
        let e = super::option_index(&listed, "news.1", "a").unwrap_err();
        assert_eq!(e.code, "invalid_target");
        // keys unknown (no content folder): the text still works
        let bare = serde_json::json!({"events": [{"event": "x.1", "options": ["OK"], "option_keys": [null]}]});
        assert_eq!(super::option_index(&bare, "x.1", "ok").unwrap(), 0);
    }
}
