//! World map point -> game screen point from the live camera (macOS 1.19.4.1).
//! The camera object (idler +0x718) holds the inverse projection at +0x110 (column-major;
//! [0] and [5] are tan(fov/2) horizontally and vertically) and the camera-to-world transform
//! at +0xd0 (rotation columns, translation = eye), the same blocks the construction ray uses.
//! Read live 2 November 2026: eye (3104, 50, 1577), look-at (3104, 9.5, 1607), fov y ~45 deg.
use crate::{
    error::{Error, Result},
    game,
    memory::Reader,
    xlayout::{self, fld},
};

const GAME: (f64, f64) = (1920.0, 1080.0);
/// Height of the map plane used for province points (the camera look-at height).
pub(super) const GROUND: f64 = 9.5;
/// Owners of the camera fields (macOS 1.19.4.1; no reviewed camera vtable).
const IDLER: xlayout::Class = xlayout::Class::new("CInGameIdler", 0x35089d8);
const CAMERA: xlayout::Class = xlayout::Class::new("idler.camera", 0);

fn floats<const N: usize>(r: &Reader<'_>, at: u64) -> Result<[f64; N]> {
    let bytes = r.read(at, 4 * N)?;
    let mut out = [0.0; N];
    for (k, c) in bytes.chunks_exact(4).enumerate() {
        let v = f32::from_le_bytes(c.try_into().unwrap());
        if !v.is_finite() || v.abs() > 1.0e6 {
            return Err(Error::new(
                "camera_unavailable",
                "Camera matrices not finite",
            ));
        }
        out[k] = f64::from(v);
    }
    Ok(out)
}

/// Screen point (game pixels) of map point (x, z), or None behind the camera.
pub(super) fn to_screen(r: &Reader<'_>, image: u64, x: f64, z: f64) -> Result<Option<(f64, f64)>> {
    to_screen_at(r, image, x, GROUND, z)
}

/// Like [`to_screen`], for a point at height `y` above the map plane (a unit model on high ground:
/// map/unitstacks.txt gives the height of every province's unit position).
pub(super) fn to_screen_at(
    r: &Reader<'_>,
    image: u64,
    x: f64,
    y: f64,
    z: f64,
) -> Result<Option<(f64, f64)>> {
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let abi = r.string_abi();
    let camera = r.u64(idler + fld(abi, &IDLER, 0x718)?)?;
    let proj: [f64; 16] = floats(r, camera + fld(abi, &CAMERA, 0x110)?)?;
    let view: [f64; 16] = floats(r, camera + fld(abi, &CAMERA, 0xd0)?)?;
    Ok(project_at(&proj, &view, x, y, z))
}

/// The camera's view matrix (moves while the camera pans or zooms).
pub(super) fn view_matrix(r: &Reader<'_>, image: u64) -> Result<[f64; 16]> {
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let abi = r.string_abi();
    let camera = r.u64(idler + fld(abi, &IDLER, 0x718)?)?;
    floats(r, camera + fld(abi, &CAMERA, 0xd0)?)
}

/// Wait until the camera has stopped moving: the view matrix is the same in two reads 45 ms
/// apart (at most `max_ms`). Replaces fixed sleeps after Find, zoom and pan inputs.
pub(super) fn wait_camera_still(process: &dyn crate::platform::Process, max_ms: u64) {
    let _phase = crate::phase::enter("camera");
    let started = std::time::Instant::now();
    let read = |p: &dyn crate::platform::Process| super::ui::read(p, view_matrix).ok();
    let mut last = read(process);
    while started.elapsed().as_millis() < u128::from(max_ms) {
        crate::phase::sleep(std::time::Duration::from_millis(45));
        let now = read(process);
        if now.is_some() && now == last {
            break;
        }
        last = now;
    }
    super::ui::trace("camera still", started);
}

/// builder 235: the camera height once a wheel burst has been eased into a movement and the
/// movement has ended. The game eases a burst over a few hundred milliseconds, so a read right
/// after the burst still shows the old height; restore_zoom then took the unmoved camera for a
/// short burst and sent a second one, and the two together took the camera fully out (fx193a,
/// 4 Dec 2026: 1936.02.10 from the Silesian border to the whole world in one second, after
/// which every army and fleet card click landed on Africa). Waits up to `start_ms` for the
/// camera to start moving, then until it is still (at most `max_ms` in all).
fn height_after_burst(
    process: &dyn crate::platform::Process,
    before: f64,
    start_ms: u64,
    max_ms: u64,
) -> Result<f64> {
    let started = std::time::Instant::now();
    let height = |p: &dyn crate::platform::Process| super::ui::read(p, camera_height);
    while started.elapsed().as_millis() < u128::from(start_ms) {
        if (height(process)? - before).abs() > 1.0 {
            break;
        }
        crate::phase::sleep(std::time::Duration::from_millis(30));
    }
    let left = max_ms.saturating_sub(started.elapsed().as_millis() as u64);
    wait_camera_still(process, left.max(100));
    height(process)
}
/// Wheel events that take the camera from `from` to `to` height, 10% each (measured live 5
/// November 2026), at least one and at most 40; pure.
pub(super) fn zoom_events(from: f64, to: f64) -> u32 {
    ((to.max(1.0) / from.max(1.0)).ln().abs() / 1.1f64.ln())
        .ceil()
        .clamp(1.0, 40.0) as u32
}
/// What restore_zoom does after its first burst (-120 per event, outward on this backend as
/// measured), from the settled heights; pure. `None`: done. `Some((pixels, events))`: one more
/// burst. A camera that went in means this backend scrolls the other way: +120 events take it
/// out to the strategic height. One still well short of it gets one short correction; one far
/// above it is brought back in (a burst never leaves the camera fully out).
pub(super) fn zoom_correction(before: f64, now: f64) -> Option<(i32, u32)> {
    if now < before - 1.0 {
        return Some((120, zoom_events(now, STRATEGIC)));
    }
    if now < STRATEGIC * 0.8 {
        return Some((-120, zoom_events(now, STRATEGIC)));
    }
    if now > STRATEGIC * 1.5 {
        return Some((120, zoom_events(now, STRATEGIC)));
    }
    None
}
/// Camera eye height above the map (larger = zoomed out).
pub(super) fn camera_height(r: &Reader<'_>, image: u64) -> Result<f64> {
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let abi = r.string_abi();
    let camera = r.u64(idler + fld(abi, &IDLER, 0x718)?)?;
    let view: [f64; 16] = floats(r, camera + fld(abi, &CAMERA, 0xd0)?)?;
    Ok(view[13])
}

/// Highest camera at which the game draws the highlighted front lines (and unit counters):
/// fronts were drawn at 750 and none showed at 932 (live 8 Nov 2026). Above it, aiming orders
/// go through the Find view, which brings the camera in.
pub(super) const AIM_MAX: f64 = 760.0;
/// builder 297: highest camera at which the army card bar is taken as drawn: the strategic
/// height with the 10% that zoom_in_to_strategic leaves as is.
pub(super) const CARD_MAX: f64 = STRATEGIC * 1.1;
/// Whether the camera is low enough for the army card bar (see `CARD_MAX`); an unread camera
/// is not judged (true: the card click's own read-back still decides).
pub(super) fn card_height_ok(process: &dyn crate::platform::Process) -> bool {
    match super::ui::read(process, camera_height) {
        Ok(h) => card_height(h),
        Err(_) => true,
    }
}
/// The pure test of [`card_height_ok`].
pub(super) fn card_height(h: f64) -> bool {
    h <= CARD_MAX
}
/// Whether the camera is low enough to aim front and offensive orders where it is.
pub(super) fn aim_height_ok(process: &dyn crate::platform::Process) -> bool {
    super::ui::read(process, camera_height).is_ok_and(|h| h <= AIM_MAX)
}
/// Highest camera at which a front line is aimed where the camera stands. The highlighted
/// fronts are drawn up to AIM_MAX, but from the strategic height (where every action that is
/// not an army order leaves the camera) a state's border is a few dozen pixels long and its
/// dashed highlight was not found: the first front order after any other action failed (live
/// 14 Nov 2026). Above this height the Find view brings the camera in.
pub(super) const FRONT_AIM_MAX: f64 = 260.0;
/// Whether the camera is low enough to pick a highlighted front where it is.
pub(super) fn front_height_ok(process: &dyn crate::platform::Process) -> bool {
    super::ui::read(process, camera_height).is_ok_and(|h| h <= FRONT_AIM_MAX)
}
/// Zoomed in closer than this, the camera is brought back out after a map action.
const CLOSE: f64 = 500.0;
/// Strategic view height (the game starts at 800; 50 is fully in, 3000 fully out).
const STRATEGIC: f64 = 750.0;
/// Scroll the map camera back out to the strategic height when an action left it close in.
pub(super) fn restore_zoom(
    process: &dyn crate::platform::Process,
    keys: &dyn crate::platform::game_input::GameInput,
) -> Result<()> {
    let _phase = crate::phase::enter("camera");
    let height = |p: &dyn crate::platform::Process| super::ui::read(p, camera_height);
    let h = height(process)?;
    if h >= CLOSE {
        return Ok(());
    }
    // One swoop: a single quick flick of wheel events that the game eases into one camera
    // movement (one event zooms about 10%, measured live 5 November 2026), then at most one
    // short correction.
    let events = |from: f64| {
        ((STRATEGIC / from.max(1.0)).ln() / 1.1f64.ln())
            .ceil()
            .clamp(1.0, 40.0) as u32
    };
    keys.scroll_burst(super::panelkit::GAME, (960.0, 540.0), -120, events(h))?;
    // the correction is judged on the camera at rest, never on a read taken mid-ease
    let now = height_after_burst(process, h, 400, 1500)?;
    if let Some((pixels, n)) = zoom_correction(h, now) {
        keys.scroll_burst(super::panelkit::GAME, (960.0, 540.0), pixels, n)?;
    }
    Ok(())
}

/// builder 287: bring the camera to `target` height in one swoop of wheel events at the screen
/// centre (the spectator camera's unit zoom), then at most one correction when this backend
/// scrolled the other way. Returns the settled height.
pub(super) fn zoom_to(
    process: &dyn crate::platform::Process,
    keys: &dyn crate::platform::game_input::GameInput,
    target: f64,
) -> Result<f64> {
    let _phase = crate::phase::enter("camera");
    // judged on a settled camera only: c287a read a camera still gliding after a Find view,
    // took the glide for this backend scrolling the other way and swooped out to 1015-1201
    wait_camera_still(process, 1500);
    let mut h = super::ui::read(process, camera_height)?;
    for _ in 0..2 {
        let Some((pixels, events)) = zoom_plan(h, target) else {
            return Ok(h);
        };
        keys.scroll_burst(super::panelkit::GAME, (960.0, 540.0), pixels, events)?;
        let now = height_after_burst(process, h, 400, 1500)?;
        if zoom_wrong_way(h, now, pixels) {
            // this backend scrolls the other way: the same plan from here, reversed
            if let Some((p, n)) = zoom_plan(now, target) {
                keys.scroll_burst(super::panelkit::GAME, (960.0, 540.0), -p, n)?;
            }
            return height_after_burst(process, now, 400, 1500);
        }
        h = now;
    }
    Ok(h)
}

/// The wheel burst that takes a settled camera from `h` to `target` (-120 per event outward on
/// this backend, as measured), None within spectator::ZOOM_TOLERANCE; pure.
pub(super) fn zoom_plan(h: f64, target: f64) -> Option<(i32, u32)> {
    if (h - target).abs() <= target * crate::spectator::ZOOM_TOLERANCE {
        return None;
    }
    Some((if target > h { -120 } else { 120 }, zoom_events(h, target)))
}

/// Whether a burst of `pixels` moved a settled camera clearly the wrong way (more than 3%:
/// a read's jitter or the end of a glide is no proof); pure.
pub(super) fn zoom_wrong_way(before: f64, now: f64, pixels: i32) -> bool {
    if pixels < 0 {
        now < before * 0.97
    } else {
        now > before * 1.03
    }
}

/// Bring a far-out camera in to the strategic height in one swoop (map icons such as air
/// bases are not drawn when the camera is far out). No-op when already at or below it.
pub(super) fn zoom_in_to_strategic(
    process: &dyn crate::platform::Process,
    keys: &dyn crate::platform::game_input::GameInput,
) -> Result<()> {
    let _phase = crate::phase::enter("camera");
    let height = |p: &dyn crate::platform::Process| super::ui::read(p, camera_height);
    let h = height(process)?;
    if h <= STRATEGIC * 1.1 {
        return Ok(());
    }
    let events = |from: f64| {
        ((from / STRATEGIC).ln() / 1.1f64.ln())
            .ceil()
            .clamp(1.0, 40.0) as u32
    };
    keys.scroll_burst(super::panelkit::GAME, (960.0, 540.0), 120, events(h))?;
    let now = height_after_burst(process, h, 400, 1500)?;
    if now > h + 1.0 {
        // This input backend scrolls the other way: undo and swoop the right way.
        keys.scroll_burst(
            super::panelkit::GAME,
            (960.0, 540.0),
            -120,
            events(now) + events(h),
        )?;
    }
    Ok(())
}

/// Screen points of map points `a` and `b` once both lie in `area` (x0, y0, x1, y1): as they are
/// when the camera already shows both at aiming height, otherwise after `find` (a Find view that
/// centres one of them) and at most two zoom-out bursts. None when they still do not fit.
#[allow(clippy::type_complexity)]
pub(super) fn frame_two(
    process: &dyn crate::platform::Process,
    keys: &dyn crate::platform::game_input::GameInput,
    a: (f64, f64),
    b: (f64, f64),
    area: (f64, f64, f64, f64),
    find: impl Fn() -> Result<()>,
) -> Result<Option<((f64, f64), (f64, f64))>> {
    let _phase = crate::phase::enter("camera");
    let inside = |p: (f64, f64)| (area.0..area.2).contains(&p.0) && (area.1..area.3).contains(&p.1);
    let project = || -> Result<(Option<(f64, f64)>, Option<(f64, f64)>)> {
        super::ui::read(process, |r, i| {
            Ok((to_screen(r, i, a.0, a.1)?, to_screen(r, i, b.0, b.1)?))
        })
    };
    let both = |pa: Option<(f64, f64)>, pb: Option<(f64, f64)>| match (pa, pb) {
        (Some(x), Some(y)) if inside(x) && inside(y) => Some((x, y)),
        _ => None,
    };
    if aim_height_ok(process) {
        let (pa, pb) = project()?;
        if let Some(found) = both(pa, pb) {
            return Ok(Some(found));
        }
    }
    find()?;
    let mut left = 24;
    for _ in 0..2 {
        let (pa, pb) = project()?;
        if let Some(found) = both(pa, pb) {
            return Ok(Some(found));
        }
        let need = |p: Option<(f64, f64)>| match p {
            Some(p) => super::glide::zoom_out_events(p, area, left),
            None => left.min(6),
        };
        let events = need(pa).max(need(pb));
        if events == 0 || left == 0 {
            break;
        }
        keys.scroll_burst(super::panelkit::GAME, (960.0, 540.0), -240, events)?;
        crate::phase::sleep(std::time::Duration::from_millis(80));
        wait_camera_still(process, 700);
        left = left.saturating_sub(events);
    }
    let (pa, pb) = project()?;
    Ok(both(pa, pb))
}

#[cfg(test)]
pub(super) fn project(proj: &[f64; 16], view: &[f64; 16], x: f64, z: f64) -> Option<(f64, f64)> {
    project_at(proj, view, x, GROUND, z)
}

/// [`project`] for a point at height `y`.
pub(super) fn project_at(
    proj: &[f64; 16],
    view: &[f64; 16],
    x: f64,
    y: f64,
    z: f64,
) -> Option<(f64, f64)> {
    let (tx, ty) = (proj[0], proj[5]);
    if tx <= 0.0 || ty <= 0.0 {
        return None;
    }
    let v = [x - view[12], y - view[13], z - view[14]];
    let col = |k: usize| [view[4 * k], view[4 * k + 1], view[4 * k + 2]];
    let dot = |a: [f64; 3]| a[0] * v[0] + a[1] * v[1] + a[2] * v[2];
    let (cx, cy, cz) = (dot(col(0)), dot(col(1)), dot(col(2)));
    if cz <= 0.01 {
        return None;
    }
    let nx = cx / cz / tx;
    let ny = cy / cz / ty;
    Some(((nx + 1.0) * GAME.0 / 2.0, (1.0 - ny) * GAME.1 / 2.0))
}

#[cfg(test)]
mod tests {
    /// builder 297: t297p2's far-out naval view (before-order.jpg) had no card bar; the
    /// strategic height and the 10% zoom_in_to_strategic leaves count as card height.
    #[test]
    fn the_card_bar_needs_the_strategic_height() {
        assert!(super::card_height(750.0));
        assert!(super::card_height(800.0));
        assert!(super::card_height(825.0));
        assert!(!super::card_height(900.0));
        assert!(!super::card_height(3000.0));
    }
    use super::*;
    #[test]
    fn the_spectator_zoom_goes_in_from_a_find_view_and_only_reverses_on_a_clear_move() {
        // c287a: from the Find view's 1015 to the unit zoom 330: in (+120), about 12 events
        let (p, n) = zoom_plan(1015.0, 330.0).unwrap();
        assert_eq!(p, 120);
        assert!((11..=13).contains(&n), "{n}");
        assert_eq!(zoom_plan(345.0, 330.0), None);
        assert_eq!(zoom_plan(641.0, 330.0).map(|x| x.0), Some(120));
        // a glide still rising by 1% is no reversal; 20% the wrong way is
        assert!(!zoom_wrong_way(674.0, 680.0, 120));
        assert!(zoom_wrong_way(674.0, 1015.0, 120));
        assert!(!zoom_wrong_way(1015.0, 400.0, 120));
    }

    #[test]
    fn a_zoom_restore_is_corrected_from_the_settled_camera_and_never_ends_fully_out() {
        // fx193a: from about 170 the first burst is 16 events; read mid-ease the camera looked
        // unmoved and a second 16 went out: 170 * 1.1^32 is past the 3000 ceiling
        let first = zoom_events(170.0, STRATEGIC);
        assert_eq!(first, 16);
        // settled where the burst meant it to be: nothing more
        assert_eq!(zoom_correction(170.0, 740.0), None);
        // settled short (a slow ease): one short correction out, not a second full burst
        assert_eq!(zoom_correction(170.0, 400.0), Some((-120, 7)));
        // the camera went in: this backend scrolls the other way, out by the other sign
        assert_eq!(zoom_correction(400.0, 300.0), Some((120, 10)));
        // fully out after all: brought back in to the strategic height
        assert_eq!(zoom_correction(170.0, 3000.0), Some((120, 15)));
    }
    #[test]
    fn the_look_at_point_projects_to_the_screen_centre() {
        let proj = [
            0.736, 0.0, 0.0, 0.0, 0.0, 0.414, 0.0, 0.0, 0.0, 0.0, 0.0, -0.1997, 0.0, 0.0, 1.0, 0.2,
        ];
        let view = [
            1.0, 0.0, 0.0, 0.0, 0.0, 0.5952, 0.8036, 0.0, 0.0, -0.8036, 0.5952, 0.0, 3103.888,
            50.0, 1576.98, 1.0,
        ];
        let (x, y) = project(&proj, &view, 3104.0, 1607.0).unwrap();
        assert!(
            (x - 960.0).abs() < 5.0 && (y - 540.0).abs() < 5.0,
            "{x} {y}"
        );
        // East (larger x) is to the right; north (larger z) is up the screen.
        assert!(project(&proj, &view, 3114.0, 1607.0).unwrap().0 > x);
        assert!(project(&proj, &view, 3104.0, 1617.0).unwrap().1 < y);
        // a unit on high ground stands higher on the screen than the flat-map point under it
        assert!(
            project_at(&proj, &view, 3104.0, GROUND + 7.0, 1607.0)
                .unwrap()
                .1
                < y
        );
    }
}
