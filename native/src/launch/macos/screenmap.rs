//! World map point -> game screen point from the live camera (macOS 1.19.4.1).
//! The camera object (idler +0x718) holds the inverse projection at +0x110 (column-major;
//! [0] and [5] are tan(fov/2) horizontally and vertically) and the camera-to-world transform
//! at +0xd0 (rotation columns, translation = eye), the same blocks the construction ray uses.
//! Read live: eye (3104, 50, 1577), look-at (3104, 9.5, 1607), fov y ~45 deg.
use crate::{
    error::{Error, Result},
    game,
    memory::Reader,
    xlayout::{self, fld},
};

const GAME: (f64, f64) = (1920.0, 1080.0);

/// The code of a camera read made while the action's screen preparation is still held (`crate::pause_guard`): the
/// camera is not yet where the action's input will find it. `ui::read` runs the preparation and reads again.
pub(super) const SCREEN_UNPREPARED: &str = "screen_unprepared";
thread_local! {
    /// A camera read was refused for a held preparation since the last [`take_unprepared`].
    static UNPREPARED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// Whether a camera read was refused for a held preparation since the last call (clears the mark).
pub(super) fn take_unprepared() -> bool {
    UNPREPARED.with(|u| u.replace(false))
}
/// Every camera read (a projection, the view, the height) first: no read of a camera the action has yet to move.
fn camera_ready() -> Result<()> {
    if crate::pause_guard::preparation_held() {
        UNPREPARED.with(|u| u.set(true));
        return Err(Error::new(
            SCREEN_UNPREPARED,
            "the camera was read before the action's screen preparation ran",
        ));
    }
    Ok(())
}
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
    camera_ready()?;
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let abi = r.string_abi();
    let camera = r.u64(idler + fld(abi, &IDLER, 0x718)?)?;
    let proj: [f64; 16] = floats(r, camera + fld(abi, &CAMERA, 0x110)?)?;
    let view: [f64; 16] = floats(r, camera + fld(abi, &CAMERA, 0xd0)?)?;
    Ok(project_at(&proj, &view, x, y, z))
}

/// The camera's view matrix (moves while the camera pans or zooms).
pub(super) fn view_matrix(r: &Reader<'_>, image: u64) -> Result<[f64; 16]> {
    camera_ready()?;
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

/// the camera height once a wheel burst has been eased into a movement and the
/// movement has ended. The game eases a burst over a few hundred milliseconds, so a read right
/// after the burst still shows the old height; restore_zoom then took the unmoved camera for a
/// short burst and sent a second one, and the two together took the camera fully out (fx193a,
/// 1936.02.10 from the Silesian border to the whole world in one second, after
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
    camera_ready()?;
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let abi = r.string_abi();
    let camera = r.u64(idler + fld(abi, &IDLER, 0x718)?)?;
    let view: [f64; 16] = floats(r, camera + fld(abi, &CAMERA, 0xd0)?)?;
    Ok(view[13])
}

/// Highest camera at which the game draws the highlighted front lines (and unit counters):
/// fronts were drawn at 750 and none showed at 932 (live). Above it, aiming orders
/// go through the Find view, which brings the camera in.
pub(super) const AIM_MAX: f64 = 760.0;
/// highest camera at which the army card bar is taken as drawn: the strategic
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
    // movement (one event zooms about 10%, measured live), then at most one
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

/// builder 287C: the zoom of the spectator camera as a CLOSED LOOP. cut9 (pr9b/pr9a) showed one
/// wheel event moving the camera anywhere from ~5% to ~36% (527 -> 57 for five events; 568 -> 498
/// for six), so no count of events fixed in advance holds: 21 moves ended fully in (height 50-60)
/// after the c287a fix that had ended them too far out. Each step sends the events the LEARNED
/// gain (log height change per event, measured on the last step) says, rounded to the nearest
/// result, halved and at most 4; reads the settled height back; learns again. It stops inside the
/// band, when no whole event gets closer, or after 12 steps; a step that moves nothing means the wheel went
/// to something over the map (a window): it stops with view_blocked.
pub(super) fn zoom_to(
    process: &dyn crate::platform::Process,
    keys: &dyn crate::platform::game_input::GameInput,
    target: f64,
) -> Result<f64> {
    use std::sync::atomic::Ordering::Relaxed;
    let _phase = crate::phase::enter("camera");
    let mut h = settled_height(process)?;
    for _ in 0..12 {
        let gain = f64::from_bits(ZOOM_GAIN.load(Relaxed));
        let Some((out, k)) = zoom_next(h, target, gain) else {
            return Ok(h);
        };
        let outward = ZOOM_OUT_PIXELS.load(Relaxed);
        let pixels = if out { outward } else { -outward };
        keys.scroll_burst(super::panelkit::GAME, (960.0, 540.0), pixels, k)?;
        let now = height_after_burst(process, h, 500, 1500)?;
        let now = if (now - h).abs() < 1.0 {
            settled_height(process)?
        } else {
            now
        };
        match zoom_learn(h, now, out, k) {
            ZoomSeen::Nothing => {
                return Err(Error::new(
                    "view_blocked",
                    "The wheel did not move the camera (a window over the map?)",
                ))
            }
            ZoomSeen::WrongWay => {
                ZOOM_OUT_PIXELS.store(-outward, Relaxed);
            }
            ZoomSeen::Gain(g) => {
                // smoothed, so one odd step does not swing the next
                ZOOM_GAIN.store(((gain + g) / 2.0).to_bits(), Relaxed);
            }
        }
        h = now;
    }
    Ok(h)
}

/// Wheel pixels per event that take the camera OUT on this backend (-120 measured; flipped once
/// when a step moves the other way).
static ZOOM_OUT_PIXELS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-120);
/// The learned |ln(height ratio)| of one wheel event (starts at 10%, measured live).
static ZOOM_GAIN: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0x3FB8_6699_6BF4_6B0D); // ln(1.1) = 0.09531

/// The camera height once it has been still for three reads 80 ms apart (at most 1.5 s).
fn settled_height(process: &dyn crate::platform::Process) -> Result<f64> {
    let started = std::time::Instant::now();
    let read = |p: &dyn crate::platform::Process| super::ui::read(p, camera_height);
    let mut last = read(process)?;
    let mut same = 0;
    while same < 2 && started.elapsed().as_millis() < 1500 {
        crate::phase::sleep(std::time::Duration::from_millis(80));
        let now = read(process)?;
        if (now - last).abs() < 0.5 {
            same += 1;
        } else {
            same = 0;
        }
        last = now;
    }
    Ok(last)
}

/// The band a zoom aims into around `target`: 0.88-1.27 of it (290-420 around the unit zoom 330).
pub(super) fn zoom_band(target: f64) -> (f64, f64) {
    (target * 0.88, target * 1.27)
}

/// The next closed-loop step from a settled height `h`: (out, events), or None when `h` is in the
/// band or no whole number of events (of `gain` each) gets closer to `target`. Pure.
pub(super) fn zoom_next(h: f64, target: f64, gain: f64) -> Option<(bool, u32)> {
    let (lo, hi) = zoom_band(target);
    if (lo..=hi).contains(&h) {
        return None;
    }
    let need = (target / h.max(1.0)).ln();
    let n = (need.abs() / gain.clamp(0.02, 1.0)).round() as u32;
    // half the events the gain says (at least one, at most 4): an unlearned gain can be off by
    // a factor of four (cut9), and half a step too short costs one more step, not a far overshoot
    let k = n.div_ceil(2).min(4);
    (k > 0).then_some((need > 0.0, k))
}

/// What one step showed.
#[derive(Debug, PartialEq)]
pub(super) enum ZoomSeen {
    /// the camera did not move
    Nothing,
    /// it moved clearly (over 3%) the other way: this backend's wheel is reversed
    WrongWay,
    /// the |ln ratio| per event measured
    Gain(f64),
}

/// Judge a step of `k` events meant `out` (or in) from `before` to `now`; pure.
pub(super) fn zoom_learn(before: f64, now: f64, out: bool, k: u32) -> ZoomSeen {
    let r = (now.max(1.0) / before.max(1.0)).ln();
    if r.abs() < 0.01 {
        return ZoomSeen::Nothing;
    }
    if (out && r < -0.03) || (!out && r > 0.03) {
        return ZoomSeen::WrongWay;
    }
    ZoomSeen::Gain((r.abs() / f64::from(k.max(1))).clamp(0.02, 1.0))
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
    /// t297p2's far-out naval view (before-order.jpg) had no card bar; the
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
    fn the_closed_loop_zoom_reaches_the_band_from_every_cut9_height_whatever_one_event_does() {
        // every camera height logged in pr9b and pr9a (cut9)
        const SEEN: [f64; 30] = [
            50.0, 57.0, 86.0, 106.0, 139.0, 168.0, 212.0, 236.0, 266.0, 287.0, 300.0, 336.0, 373.0,
            415.0, 450.0, 498.0, 527.0, 568.0, 642.0, 685.0, 764.0, 828.0, 923.0, 988.0, 1055.0,
            1085.0, 1214.0, 1254.0, 1262.0, 1500.0,
        ];
        let (lo, hi) = zoom_band(330.0);
        // the game's true gain per event: 5% to 45% (pr9b: 527 -> 57 for five events is ~36%)
        for true_gain in [0.05, 0.0953, 0.2, 0.36, 0.45] {
            for start in SEEN {
                let (mut h, mut gain) = (start, 0.0953);
                let mut lowest = h;
                for _ in 0..12 {
                    let Some((out, k)) = zoom_next(h, 330.0, gain) else {
                        break;
                    };
                    let now = h * (if out { 1.0 } else { -1.0 } * true_gain * f64::from(k)).exp();
                    let now = now.clamp(50.0, 3000.0);
                    match zoom_learn(h, now, out, k) {
                        ZoomSeen::Gain(g) => gain = (gain + g) / 2.0,
                        other => panic!("{other:?} from {h} to {now}"),
                    }
                    h = now;
                    lowest = lowest.min(h);
                }
                if true_gain <= 0.2 {
                    // a band wider than one event is always reached
                    assert!(
                        (lo..=hi).contains(&h),
                        "gain {true_gain} from {start}: ended {h}"
                    );
                } else {
                    // one event wider than the band: the nearest a whole event gets
                    assert!(
                        (330.0 / h).ln().abs() <= true_gain * 0.75 + 0.05,
                        "gain {true_gain} from {start}: ended {h}"
                    );
                }
                // never down to the fully-in view (50-60) the cut9 moves ended in, even with a
                // first step on a gain four times too small
                assert!(
                    lowest > 100.0 || lowest >= start - 1.0,
                    "gain {true_gain} from {start}: down to {lowest}"
                );
            }
        }
    }

    #[test]
    fn a_step_that_moves_nothing_or_the_wrong_way_is_named() {
        assert_eq!(zoom_learn(400.0, 401.0, false, 2), ZoomSeen::Nothing);
        assert_eq!(zoom_learn(400.0, 480.0, false, 2), ZoomSeen::WrongWay);
        // a small move the wrong way (under 3%) is a gain, not proof of a reversed wheel
        assert!(matches!(
            zoom_learn(1000.0, 1020.0, false, 1),
            ZoomSeen::Gain(_)
        ));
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
