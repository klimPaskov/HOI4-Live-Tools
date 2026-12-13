//! Ordinary macOS key and mouse input to one owned game window. An event is
//! posted only while the front-most on-screen window belongs to the owned
//! process; anything else refuses before sending. Needs the Accessibility
//! permission of the responsible app. Clicks target game-logical points inside
//! the owned window's content rectangle. No text, activation or engine call.
use super::{key_hazards, key_once};
mod occlusion;
use crate::{
    error::{Error, Result},
    gui::macos::{self, Geometry},
    platform::Process,
};
use std::ffi::c_void;

type CFTypeRef = *const c_void;
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(array: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
    fn CFDictionaryGetValue(dict: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn CFNumberGetValue(number: CFTypeRef, kind: isize, out: *mut c_void) -> bool;
    fn CFRelease(value: CFTypeRef);
    fn CFDataGetLength(data: CFTypeRef) -> isize;
    fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
}
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    static kCGWindowOwnerPID: CFTypeRef;
    static kCGWindowLayer: CFTypeRef;
    static kCGWindowBounds: CFTypeRef;
    static kCGWindowNumber: CFTypeRef;
    fn CGWindowListCreateImage(rect: Rect, option: u32, window: u32, image: u32) -> CFTypeRef;
    fn CGImageGetWidth(image: CFTypeRef) -> usize;
    fn CGImageGetHeight(image: CFTypeRef) -> usize;
    fn CGImageGetBytesPerRow(image: CFTypeRef) -> usize;
    fn CGImageGetBitsPerPixel(image: CFTypeRef) -> usize;
    fn CGImageGetDataProvider(image: CFTypeRef) -> CFTypeRef;
    fn CGDataProviderCopyData(provider: CFTypeRef) -> CFTypeRef;
    fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> CFTypeRef;
    fn CGRectMakeWithDictionaryRepresentation(dict: CFTypeRef, rect: *mut Rect) -> bool;
    fn CGEventCreateKeyboardEvent(source: CFTypeRef, key: u16, down: bool) -> CFTypeRef;
    fn CGEventCreate(source: CFTypeRef) -> CFTypeRef;
    fn CGEventGetLocation(event: CFTypeRef) -> Point;
    fn CGEventSetFlags(event: CFTypeRef, flags: u64);
    fn CGEventGetFlags(event: CFTypeRef) -> u64;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    fn CGEventSetType(event: CFTypeRef, kind: u32);
    fn CGEventCreateMouseEvent(
        source: CFTypeRef,
        kind: u32,
        point: Point,
        button: u32,
    ) -> CFTypeRef;
    fn CGEventPost(tap: u32, event: CFTypeRef);
    fn CGEventCreateScrollWheelEvent(
        source: CFTypeRef,
        units: u32,
        wheel_count: u32,
        wheel1: i32,
        ...
    ) -> CFTypeRef;
}
#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
}
const ON_SCREEN_ONLY: u32 = 1;
const EXCLUDE_DESKTOP: u32 = 1 << 4;
const NUMBER_SINT32: isize = 3;
const HID_EVENT_TAP: u32 = 0;
const LEFT_MOUSE_DOWN: u32 = 1;
const LEFT_MOUSE_UP: u32 = 2;
const MOUSE_MOVED: u32 = 5;
const LEFT_MOUSE_DRAGGED: u32 = 6;
const LEFT_BUTTON: u32 = 0;
const RIGHT_MOUSE_DOWN: u32 = 3;
const RIGHT_MOUSE_UP: u32 = 4;
const RIGHT_MOUSE_DRAGGED: u32 = 7;
const RIGHT_BUTTON: u32 = 1;

use super::game_input::{find_digit_code, GameInput};
pub use super::game_input::{Capture, Key, Point, Rect};
#[derive(Clone, Copy, Debug, PartialEq)]
struct Window {
    id: u32,
    owner: i32,
    bounds: Rect,
}
/// The window list for the identity check in `preflight`, reused for up to 150 ms: a key press
/// or click sequence runs several preflights within a few frames, and each fresh list cost a
/// round trip to the window server (about 10% of a map action, profiled 6 Nov 2026). The
/// occlusion check at the click point still reads a fresh list on every click.
fn windows_recent() -> Result<Vec<Window>> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static RECENT: Mutex<Option<(Instant, Vec<Window>)>> = Mutex::new(None);
    if let Ok(cache) = RECENT.lock() {
        if let Some((at, list)) = cache.as_ref() {
            if at.elapsed() < Duration::from_millis(150) {
                return Ok(list.clone());
            }
        }
    }
    let list = windows()?;
    if let Ok(mut cache) = RECENT.lock() {
        *cache = Some((Instant::now(), list.clone()));
    }
    Ok(list)
}
/// Normal on-screen windows in current front-to-back order.
fn windows() -> Result<Vec<Window>> {
    unsafe {
        let list = CGWindowListCopyWindowInfo(ON_SCREEN_ONLY | EXCLUDE_DESKTOP, 0);
        if list.is_null() {
            return Err(Error::new("input_unavailable", "Window list unavailable"));
        }
        let mut found = Vec::new();
        for index in 0..CFArrayGetCount(list) {
            let window = CFArrayGetValueAtIndex(list, index);
            if number(window, kCGWindowLayer) != Some(0) {
                continue;
            }
            let mut rect = Rect::default();
            let dict = CFDictionaryGetValue(window, kCGWindowBounds);
            if let (Some(id), Some(owner)) = (
                number(window, kCGWindowNumber),
                number(window, kCGWindowOwnerPID),
            ) {
                if id > 0
                    && !dict.is_null()
                    && CGRectMakeWithDictionaryRepresentation(dict, &mut rect)
                {
                    found.push(Window {
                        id: id as u32,
                        owner,
                        bounds: rect,
                    });
                }
            }
        }
        CFRelease(list);
        Ok(found)
    }
}
fn content(geometry: &Geometry) -> Rect {
    let [x, y, w, h] = geometry.client.map(f64::from);
    Rect {
        origin: Point { x, y },
        size: Point { x: w, y: h },
    }
}
/// Corroborate a memory-derived content rectangle, without deriving it from a
/// title-bar constant or selecting the largest window. Refuse ambiguous matches.
fn select_window(pid: i32, client: Rect, windows: &[Window]) -> Result<Window> {
    let matches: Vec<_> = windows
        .iter()
        .filter(|w| {
            let frame = w.bounds;
            let decoration = client.origin.y - frame.origin.y;
            w.owner == pid
                && frame.origin.x == client.origin.x
                && frame.size.x == client.size.x
                && (0.0..=40.0).contains(&decoration)
                && frame.origin.y + frame.size.y == client.origin.y + client.size.y
        })
        .copied()
        .collect();
    if matches.len() != 1 {
        return Err(Error::new(
            "input_geometry_unverified",
            "One owned OS window must match the fresh native content rectangle",
        ));
    }
    let selected = matches[0];
    // ScreenCaptureKit can add a same-owner normal window entirely within the
    // game's title decoration (the sharing indicator). It cannot cover a game
    // control. Permit only that narrow region; a foreign window, overlapping
    // child, modal elsewhere or invalid rectangle still refuses. SDL input
    // focus is independently required by the witnessed native profile.
    if windows.iter().take_while(|w| **w != selected).any(|w| {
        let b = w.bounds;
        w.owner != pid
            || ![b.origin.x, b.origin.y, b.size.x, b.size.y]
                .iter()
                .all(|v| v.is_finite())
            || b.size.x <= 0.0
            || b.size.y <= 0.0
            || b.origin.x < selected.bounds.origin.x
            || b.origin.y < selected.bounds.origin.y
            || b.origin.x + b.size.x > selected.bounds.origin.x + selected.bounds.size.x
            || b.origin.y + b.size.y > client.origin.y
    }) {
        return Err(Error::new(
            "input_target_not_frontmost",
            "The exact owned game client is not frontmost; no input was sent",
        ));
    }
    Ok(selected)
}
/// Capture the owned window's client area (needs Screen Recording permission).
fn capture_client(id: u32, content: Rect, game: (u32, u32)) -> Result<Capture> {
    // SAFETY: CoreGraphics objects are released below; the copied bytes are owned.
    unsafe {
        // kCGWindowListOptionIncludingWindow, kCGWindowImageBoundsIgnoreFraming.
        let image = CGWindowListCreateImage(content, 1 << 3, id, 1);
        if image.is_null() {
            return Err(Error::new(
                "capture_unavailable",
                "Window capture unavailable (Screen Recording permission or locked screen)",
            ));
        }
        let width = CGImageGetWidth(image);
        let height = CGImageGetHeight(image);
        let stride = CGImageGetBytesPerRow(image);
        let bits = CGImageGetBitsPerPixel(image);
        let data = CGDataProviderCopyData(CGImageGetDataProvider(image));
        CFRelease(image);
        if data.is_null() || bits != 32 {
            if !data.is_null() {
                CFRelease(data);
            }
            return Err(Error::new(
                "capture_unavailable",
                "Unexpected capture format",
            ));
        }
        let len = CFDataGetLength(data) as usize;
        let bytes = std::slice::from_raw_parts(CFDataGetBytePtr(data), len).to_vec();
        CFRelease(data);
        if len < stride * height {
            return Err(Error::new("capture_unavailable", "Short capture"));
        }
        Ok(Capture {
            width,
            height,
            stride,
            scale: width as f64 / f64::from(game.0),
            data: bytes,
        })
    }
}

/// Global point for a game-logical pixel; refuses points outside the client.
pub fn client_point(content: Rect, x: f64, y: f64) -> Result<Point> {
    if !(0.0..content.size.x).contains(&x) || !(0.0..content.size.y).contains(&y) {
        return Err(Error::new(
            "invalid_arguments",
            "Point outside the owned game client area",
        ));
    }
    Ok(Point {
        x: content.origin.x + x,
        y: content.origin.y + y,
    })
}

fn number(dict: CFTypeRef, key: CFTypeRef) -> Option<i32> {
    let mut out = 0i32;
    // SAFETY: dict is a live CFDictionary; the value, if any, is a CFNumber.
    unsafe {
        let value = CFDictionaryGetValue(dict, key);
        (!value.is_null() && CFNumberGetValue(value, NUMBER_SINT32, (&mut out as *mut i32).cast()))
            .then_some(out)
    }
}

/// Owner pid of the front-most normal (layer 0) on-screen window.
pub fn frontmost_window_owner() -> Result<Option<i32>> {
    // SAFETY: the returned array is released below; entries are borrowed.
    unsafe {
        let list = CGWindowListCopyWindowInfo(ON_SCREEN_ONLY | EXCLUDE_DESKTOP, 0);
        if list.is_null() {
            return Err(Error::new("input_unavailable", "Window list unavailable"));
        }
        let mut owner = None;
        for index in 0..CFArrayGetCount(list) {
            let window = CFArrayGetValueAtIndex(list, index);
            if number(window, kCGWindowLayer) == Some(0) {
                owner = number(window, kCGWindowOwnerPID);
                break;
            }
        }
        CFRelease(list);
        Ok(owner)
    }
}

/// The release is cleanup, not new authorization. Preserve the first failure
/// while still attempting mouse-up at the last successfully posted position.
#[allow(clippy::too_many_arguments)]
fn drag_sequence(
    a: Point,
    b: Point,
    kinds: (u32, u32, u32),
    steps: u32,
    step_ms: u64,
    check: impl FnMut() -> Result<()>,
    before_down: impl FnMut() -> Result<()>,
    post: impl FnMut(u32, Point) -> Result<()>,
    pause: impl FnMut(std::time::Duration),
) -> Result<()> {
    drag_path_sequence(
        &[a, b],
        kinds,
        steps,
        step_ms,
        check,
        before_down,
        post,
        pause,
    )
}

/// A drag through every point of `path` with the button held: down at the first point, `steps`
/// dragged events along each leg, up at the last point reached.
#[allow(clippy::too_many_arguments)]
fn drag_path_sequence(
    path: &[Point],
    kinds: (u32, u32, u32),
    steps: u32,
    step_ms: u64,
    mut check: impl FnMut() -> Result<()>,
    mut before_down: impl FnMut() -> Result<()>,
    mut post: impl FnMut(u32, Point) -> Result<()>,
    mut pause: impl FnMut(std::time::Duration),
) -> Result<()> {
    let (down, dragged, up) = kinds;
    let Some(&a) = path.first() else {
        return Err(Error::new(
            "invalid_arguments",
            "A drag needs at least one point",
        ));
    };
    let settle = std::time::Duration::from_millis(64);
    check()?;
    post(MOUSE_MOVED, a)?;
    pause(settle);
    check()?;
    before_down()?;
    check()?;
    if let Err(error) = post(down, a) {
        // An attempted down can have been delivered despite a transport error.
        if post(up, a).is_err() {
            let _ = post(up, a);
        }
        return Err(error);
    }
    let mut last = a;
    let result = (|| {
        pause(settle);
        for (n, leg) in path.windows(2).enumerate() {
            let (a, b) = (leg[0], leg[1]);
            // a leg is straight: one dragged event per ~48 px of it is the same stroke as
            // `steps` events (an 8-state offensive line took 4.2 s at 16 steps a leg, rd1)
            let length = ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
            let leg_steps = ((length / 48.0).ceil() as u32).clamp(2, steps.max(2));
            if n > 0 {
                // the bend: the game reads the cursor once a frame
                pause(std::time::Duration::from_millis(step_ms));
            }
            for step in 1..=leg_steps {
                check()?;
                let t = f64::from(step) / f64::from(leg_steps);
                let point = Point {
                    x: a.x + (b.x - a.x) * t,
                    y: a.y + (b.y - a.y) * t,
                };
                post(dragged, point)?;
                last = point;
                pause(std::time::Duration::from_millis(step_ms));
            }
        }
        pause(settle);
        Ok(())
    })();
    let release = post(up, last);
    result.and(release)
}

/// A click can be cancelled after its pointer settle. Once down was attempted,
/// release is unconditional and a failed release gets one cleanup retry.
#[cfg(test)]
fn click_sequence(
    point: Point,
    down: u32,
    up: u32,
    check: impl FnMut() -> Result<()>,
    post: impl FnMut(u32, Point) -> Result<()>,
    pause: impl FnMut(std::time::Duration),
) -> Result<()> {
    click_sequence_checked(point, (down, up), check, || Ok(()), post, pause)
}
fn click_sequence_checked(
    point: Point,
    (down, up): (u32, u32),
    mut check: impl FnMut() -> Result<()>,
    mut before_down: impl FnMut() -> Result<()>,
    mut post: impl FnMut(u32, Point) -> Result<()>,
    mut pause: impl FnMut(std::time::Duration),
) -> Result<()> {
    check()?;
    post(MOUSE_MOVED, point)?;
    // About two game frames each: the hover lands before the press, the press before the
    // release (shortened from 60/50/40 ms for play speed, 6 Nov 2026).
    pause(std::time::Duration::from_millis(35));
    check()?;
    before_down()?;
    check()?;
    let dispatched = post(down, point);
    if dispatched.is_ok() {
        pause(std::time::Duration::from_millis(35));
    }
    let released = post(up, point);
    if released.is_err() {
        let _ = post(up, point);
    }
    pause(std::time::Duration::from_millis(25));
    dispatched.and(released)
}

/// A Dock that hides automatically stays shown while the pointer rests at its screen edge, and
/// its display-sized window then covers every point of the game; a Notification Center banner
/// leaves after a few seconds (see `mouse_occlusion::transient_cover`). When such a transient
/// window is what refuses the point (or the Dock is shown): move the pointer (no button) to the
/// middle of the game window, then look again every TRANSIENT_POLL for up to TRANSIENT_WAIT
/// (about ten seconds): while the Dock is shown keep waiting; else move back to the target and
/// check the point again. A window that stays keeps the refusal, and any other window's refusal
/// ends the wait at once, so no click is ever sent while a foreign window may take it. bu193fd
/// (4 Dec 2026): the 1.5-second wait of this check ran out while the Dock stayed revealed, and
/// four event answers were refused within 15 real seconds.
fn dock_retry(
    first: Result<()>,
    mut dock_shown: impl FnMut() -> Result<bool>,
    mut move_to: impl FnMut(Point) -> Result<()>,
    mut pause: impl FnMut(std::time::Duration),
    (rest, point): (Point, Point),
    mut check: impl FnMut() -> Result<()>,
) -> Result<()> {
    let Err(refused) = first else {
        return Ok(());
    };
    if refused.code != "input_point_occluded"
        || !(crate::platform::mouse_occlusion::is_transient(&refused)
            || matches!(dock_shown(), Ok(true)))
    {
        return Err(refused);
    }
    move_to(rest)?;
    let polls = TRANSIENT_WAIT.as_millis() / TRANSIENT_POLL.as_millis();
    for _ in 0..polls {
        pause(TRANSIENT_POLL);
        if matches!(dock_shown(), Ok(true)) {
            continue;
        }
        move_to(point)?;
        pause(std::time::Duration::from_millis(35));
        match check() {
            Ok(()) => return Ok(()),
            Err(e) if crate::platform::mouse_occlusion::is_transient(&e) => move_to(rest)?,
            Err(e) => return Err(e),
        }
    }
    Err(Error::new(
        refused.code,
        format!(
            "{} (still covered after {} s of waiting; the click was not sent)",
            refused.message,
            TRANSIENT_WAIT.as_secs()
        ),
    ))
}

/// How long a click point covered by a transient window is waited out (see `dock_retry`).
const TRANSIENT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);
/// How often the covered point is looked at again while it is waited out.
const TRANSIENT_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// One pointer move with no button and no modifier.
fn post_move(point: Point) -> Result<()> {
    // SAFETY: a null source is allowed; the event is released after posting.
    unsafe {
        let moved = CGEventCreateMouseEvent(std::ptr::null(), MOUSE_MOVED, point, LEFT_BUTTON);
        if moved.is_null() {
            return Err(Error::new("input_unavailable", "Mouse event unavailable"));
        }
        CGEventSetFlags(moved, 0);
        CGEventPost(HID_EVENT_TAP, moved);
        CFRelease(moved);
    }
    Ok(())
}

/// Allocate the complete ordinary mouse sequence before any event is posted.
/// The final target/deadline check therefore follows down-event allocation,
/// and cleanup never needs a new allocation after possible delivery.
struct MouseEvents([CFTypeRef; 3]);
impl MouseEvents {
    fn new(point: Point) -> Result<Self> {
        let events = Self(
            [MOUSE_MOVED, LEFT_MOUSE_DOWN, LEFT_MOUSE_UP].map(|kind| unsafe {
                CGEventCreateMouseEvent(std::ptr::null(), kind, point, LEFT_BUTTON)
            }),
        );
        if events.0.iter().any(|event| event.is_null()) {
            return Err(Error::new(
                "input_unavailable",
                "Complete ordinary mouse event sequence unavailable",
            ));
        }
        for &event in &events.0 {
            unsafe {
                CGEventSetFlags(event, 0);
            }
        }
        Ok(events)
    }
    fn post(&self, kind: u32) -> Result<()> {
        let index = match kind {
            MOUSE_MOVED => 0,
            LEFT_MOUSE_DOWN => 1,
            LEFT_MOUSE_UP => 2,
            _ => {
                return Err(Error::new(
                    "input_unavailable",
                    "Unknown ordinary mouse event",
                ))
            }
        };
        unsafe {
            CGEventPost(HID_EVENT_TAP, self.0[index]);
        }
        Ok(())
    }
}
impl Drop for MouseEvents {
    fn drop(&mut self) {
        for &event in &self.0 {
            if !event.is_null() {
                unsafe {
                    CFRelease(event);
                }
            }
        }
    }
}

enum ProcessBinding<'p> {
    Borrowed(&'p (dyn Process + Send + Sync)),
    Owned(std::sync::Arc<dyn Process + Send + Sync>),
}
impl ProcessBinding<'_> {
    fn get(&self) -> &(dyn Process + Send + Sync) {
        match self {
            Self::Borrowed(process) => *process,
            Self::Owned(process) => process.as_ref(),
        }
    }
}
pub struct MacKeys<'p> {
    pid: i32,
    process: ProcessBinding<'p>,
    geometry: Geometry,
    window: Window,
    input_guards: Vec<&'p (dyn Fn() -> Result<()> + Send + Sync)>,
}
impl<'p> MacKeys<'p> {
    pub fn bind(process: &'p (dyn Process + Send + Sync)) -> Result<Self> {
        let pid = process
            .identity()
            .ok_or_else(|| Error::new("input_unavailable", "Owned process identity required"))?
            .pid;
        let geometry = macos::observe(process)?;
        geometry.require_profile()?;
        let window = select_window(pid, content(&geometry), &windows()?)?;
        let bound = Self {
            pid,
            process: ProcessBinding::Borrowed(process),
            geometry,
            window,
            input_guards: Vec::new(),
        };
        bound.preflight()?;
        Ok(bound)
    }
    /// Borrow the original binding with an additional per-action deadline/lease
    /// fence. A guarded view cannot outlive either its owner or the fence.
    pub(crate) fn guarded<'a>(
        &'a self,
        process: &'a (dyn Process + Send + Sync),
        check: &'a (dyn Fn() -> Result<()> + Send + Sync),
    ) -> Result<MacKeys<'a>> {
        if process.identity() != self.process.get().identity()
            || process.image_base() != self.process.get().image_base()
            || process.string_abi() != self.process.get().string_abi()
        {
            return Err(Error::new(
                "ownership_changed",
                "Guarded input reader differs from its binding",
            ));
        }
        let mut input_guards = self.input_guards.clone();
        input_guards.push(check);
        Ok(MacKeys {
            pid: self.pid,
            process: ProcessBinding::Borrowed(process),
            geometry: self.geometry.clone(),
            window: self.window,
            input_guards,
        })
    }
    pub fn capture(&self, game: (u32, u32)) -> Result<Capture> {
        let content = self.verified_content(game)?;
        let result = capture_client(self.window.id, content, game)?;
        self.preflight()?;
        Ok(result)
    }
    fn verified_content(&self, game: (u32, u32)) -> Result<Rect> {
        if game != (1920, 1080) {
            return Err(Error::new(
                "input_geometry_unverified",
                "Mac input profile differs from requested game dimensions",
            ));
        }
        self.preflight()?;
        Ok(content(&self.geometry))
    }
    /// Fresh process, SDL/graphics witnesses and exact OS window before input.
    pub fn preflight(&self) -> Result<()> {
        let _phase = crate::phase::enter("input.check");
        for check in &self.input_guards {
            check()?;
        }
        if !unsafe { AXIsProcessTrusted() } {
            return Err(Error::new(
                "input_permission_denied",
                "Accessibility permission is required for ordinary input",
            ));
        }
        if let Some(owner) = occlusion::system_prompt()? {
            return Err(Error::new(
                "system_dialog_open",
                format!(
                    "A system dialog ({owner}) is on screen: it takes the keyboard and clicks, and \
                     only the machine's owner may answer it; no input is sent until it is gone"
                ),
            ));
        }
        let current = macos::observe(self.process.get())?;
        current.require_profile()?;
        if !current.same_binding(&self.geometry) {
            return Err(Error::new(
                "input_geometry_changed",
                "Native game geometry or window binding changed; rebind required",
            ));
        }
        if select_window(self.pid, content(&current), &windows_recent()?)? != self.window {
            return Err(Error::new(
                "input_geometry_changed",
                "Owned OS window changed; rebind required",
            ));
        }
        self.process.get().check()?;
        for check in &self.input_guards {
            check()?;
        }
        Ok(())
    }
    /// The exact pointer point must reach this window through the current OS
    /// stack, including nonzero-level overlays. The system cursor exception is
    /// independently typed; a game GUI hit beneath an OS overlay is insufficient.
    fn point_preflight(&self, point: Point) -> Result<()> {
        let _phase = crate::phase::enter("input.check");
        self.preflight()?;
        let b = self.window.bounds;
        let rest = Point {
            x: b.origin.x + b.size.x / 2.0,
            y: b.origin.y + b.size.y / 2.0,
        };
        dock_retry(
            occlusion::require(self.window, point),
            occlusion::dock_shown,
            post_move,
            std::thread::sleep,
            (rest, point),
            || {
                self.preflight()?;
                occlusion::require(self.window, point)
            },
        )?;
        self.process.get().check()?;
        for check in &self.input_guards {
            check()?;
        }
        Ok(())
    }
    /// Read-only combined-session state. Never release user-held input to make
    /// a production receipt pass. Recheck the owned geometry on both sides.
    pub(crate) fn confirm_input_idle(&self) -> Result<()> {
        self.preflight()?;
        // CoreGraphics combined session state (1), not just this source's events.
        let busy = unsafe {
            CGEventSourceFlagsState(1) & 0x00df_0000 != 0
                || (0..32).any(|button| CGEventSourceButtonState(1, button))
                || (0..128).any(|key| CGEventSourceKeyState(1, key))
        };
        if busy {
            return Err(Error::new(
                "input_busy",
                "A session key, button or modifier is held",
            ));
        }
        self.preflight()
    }
    /// One left click at a game-logical point after a fresh front-most check:
    /// move, settle, press, release. The cursor stays where it clicked.
    pub fn click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        self.click_checked(game, x, y, &|| Ok(()))
    }
    /// One ordinary unmodified click with an additional post-move check before
    /// down. Any failure may follow cursor motion; it is not proof of no input.
    pub(crate) fn click_checked(
        &self,
        game: (u32, u32),
        x: f64,
        y: f64,
        before_down: &dyn Fn() -> Result<()>,
    ) -> Result<Point> {
        let point = client_point(self.verified_content(game)?, x, y)?;
        let events = MouseEvents::new(point)?;
        click_sequence_checked(
            point,
            (LEFT_MOUSE_DOWN, LEFT_MOUSE_UP),
            || self.point_preflight(point),
            before_down,
            |kind, _| events.post(kind),
            std::thread::sleep,
        )?;
        Ok(point)
    }
    /// Read the current OS cursor in the same screen coordinate space used by
    /// CGEvent mouse posts. Creating this snapshot posts no event.
    pub(crate) fn confirm_cursor_at(&self, game: (u32, u32), x: f64, y: f64) -> Result<()> {
        let expected = client_point(self.verified_content(game)?, x, y)?;
        let actual = unsafe {
            let event = CGEventCreate(std::ptr::null());
            if event.is_null() {
                return Err(Error::new(
                    "input_unavailable",
                    "Current cursor snapshot unavailable",
                ));
            }
            let point = CGEventGetLocation(event);
            CFRelease(event);
            point
        };
        if actual != expected {
            return Err(Error::new(
                "input_cursor_changed",
                "OS cursor differs from the original construction target",
            ));
        }
        self.preflight()
    }
    /// One left-button drag between game-logical points in small steps, after a
    /// fresh front-most check. Used to pan views; never to move game objects.
    pub fn drag(&self, game: (u32, u32), from: (f64, f64), to: (f64, f64)) -> Result<()> {
        self.drag_with(game, from, to, false, &|| Ok(()))
    }
    /// Revalidate the original drag origin after cursor settling and before
    /// mouse-down. Later motion retains the ordinary guards, while allowing the
    /// intended geometry change. No callback can suppress release cleanup.
    pub(crate) fn drag_checked(
        &self,
        game: (u32, u32),
        from: (f64, f64),
        to: (f64, f64),
        before_down: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        self.drag_with(game, from, to, false, before_down)
    }
    /// One left click with Shift held, after a fresh front-most check. The
    /// game reads Shift through a modifier (flags-changed) event carrying the
    /// device-dependent left-shift bit; a plain key-down or flags on the mouse
    /// events alone reach army cards but not the division list.
    pub fn shift_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        self.modifier_click(game, x, y, 56, 0x2_0002, [100, 250, 60, 150])
    }
    /// One left click with Control held (left-control key 59, its device bit), posted the way
    /// Shift is: the game's Ctrl+Click toggles a division row of an army's list.
    pub fn ctrl_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        self.modifier_click(game, x, y, 59, 0x4_0001, [100, 250, 60, 150])
    }
    /// One left click with Command held (left-command key 55, its device bit).
    pub fn cmd_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        self.modifier_click(game, x, y, 55, 0x10_0008, [100, 250, 60, 150])
    }
    fn modifier_click(
        &self,
        game: (u32, u32),
        x: f64,
        y: f64,
        modifier_key: u16,
        modifier_flags: u64,
        pauses: [u64; 4],
    ) -> Result<Point> {
        const FLAGS_CHANGED: u32 = 12;
        let point = client_point(self.verified_content(game)?, x, y)?;
        let pause = |ms: u64| crate::phase::sleep(std::time::Duration::from_millis(ms));
        // SAFETY: a null source is allowed; every event is released after posting.
        unsafe {
            let post = |event: CFTypeRef, flags: u64, pointer: bool| -> Result<()> {
                if event.is_null() {
                    return Err(Error::new("input_unavailable", "Input event unavailable"));
                }
                CGEventSetFlags(event, flags);
                let ready = if pointer {
                    self.point_preflight(point)
                } else {
                    Ok(())
                };
                if ready.is_ok() {
                    CGEventPost(HID_EVENT_TAP, event);
                }
                CFRelease(event);
                ready
            };
            let modifier = |down: bool| -> Result<()> {
                let event = CGEventCreateKeyboardEvent(std::ptr::null(), modifier_key, down);
                if !event.is_null() {
                    CGEventSetType(event, FLAGS_CHANGED);
                }
                post(event, if down { modifier_flags } else { 0 }, false)
            };
            post(
                CGEventCreateMouseEvent(std::ptr::null(), MOUSE_MOVED, point, LEFT_BUTTON),
                0,
                true,
            )?;
            pause(pauses[0]);
            self.preflight()?;
            modifier(true)?;
            pause(pauses[1]);
            let result = (|| {
                self.preflight()?;
                post(
                    CGEventCreateMouseEvent(std::ptr::null(), LEFT_MOUSE_DOWN, point, LEFT_BUTTON),
                    modifier_flags,
                    true,
                )?;
                pause(pauses[2]);
                post(
                    CGEventCreateMouseEvent(std::ptr::null(), LEFT_MOUSE_UP, point, LEFT_BUTTON),
                    modifier_flags,
                    false,
                )
            })();
            pause(pauses[3]);
            // Always release the modifier, even when the click failed.
            modifier(false)?;
            result?;
        }
        Ok(point)
    }
    /// One right click at a game-logical point after a fresh front-most check.
    pub fn right_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        let point = client_point(self.verified_content(game)?, x, y)?;
        for (kind, button, pause) in [
            (MOUSE_MOVED, LEFT_BUTTON, 60),
            (RIGHT_MOUSE_DOWN, RIGHT_BUTTON, 50),
            (RIGHT_MOUSE_UP, RIGHT_BUTTON, 40),
        ] {
            if kind == LEFT_MOUSE_DOWN || kind == RIGHT_MOUSE_DOWN {
                self.preflight()?;
            }
            // SAFETY: a null source is allowed; the event is released after posting.
            unsafe {
                let event = CGEventCreateMouseEvent(std::ptr::null(), kind, point, button);
                if event.is_null() {
                    return Err(Error::new("input_unavailable", "Mouse event unavailable"));
                }
                let ready = if kind == RIGHT_MOUSE_UP || kind == LEFT_MOUSE_UP {
                    Ok(()) // Release cleanup is never suppressed by occlusion.
                } else {
                    self.point_preflight(point)
                };
                if ready.is_ok() {
                    CGEventPost(HID_EVENT_TAP, event);
                }
                CFRelease(event);
                ready?;
            }
            crate::phase::sleep(std::time::Duration::from_millis(pause));
        }
        Ok(point)
    }
    /// One right-button drag between game-logical points (battle-plan lines),
    /// after a fresh front-most check.
    pub fn right_drag(&self, game: (u32, u32), from: (f64, f64), to: (f64, f64)) -> Result<()> {
        self.drag_with(game, from, to, true, &|| Ok(()))
    }
    /// A right-button drag through every point of `points` (game-logical), one stroke.
    pub fn right_drag_path(&self, game: (u32, u32), points: &[(f64, f64)]) -> Result<()> {
        self.drag_path_with(game, points, true)
    }
    /// A left-button drag through every point of `points` (game-logical), one stroke.
    pub fn drag_path(&self, game: (u32, u32), points: &[(f64, f64)]) -> Result<()> {
        self.drag_path_with(game, points, false)
    }
    fn drag_path_with(&self, game: (u32, u32), points: &[(f64, f64)], right: bool) -> Result<()> {
        let (down, dragged, up, button) = if right {
            (
                RIGHT_MOUSE_DOWN,
                RIGHT_MOUSE_DRAGGED,
                RIGHT_MOUSE_UP,
                RIGHT_BUTTON,
            )
        } else {
            (
                LEFT_MOUSE_DOWN,
                LEFT_MOUSE_DRAGGED,
                LEFT_MOUSE_UP,
                LEFT_BUTTON,
            )
        };
        self.preflight()?;
        let content = self.verified_content(game)?;
        let path = points
            .iter()
            .map(|p| client_point(content, p.0, p.1))
            .collect::<Result<Vec<_>>>()?;
        let post = |kind: u32, point: Point| -> Result<()> {
            // SAFETY: a null source is allowed; the event is released after posting.
            unsafe {
                let event = CGEventCreateMouseEvent(std::ptr::null(), kind, point, button);
                if event.is_null() {
                    return Err(Error::new("input_unavailable", "Mouse event unavailable"));
                }
                let ready = if kind == up {
                    Ok(())
                } else {
                    self.point_preflight(point)
                };
                if ready.is_ok() {
                    CGEventPost(HID_EVENT_TAP, event);
                }
                CFRelease(event);
                ready?;
            }
            Ok(())
        };
        drag_path_sequence(
            &path,
            (down, dragged, up),
            16,
            30,
            || self.preflight(),
            || Ok(()),
            post,
            std::thread::sleep,
        )
    }
    fn drag_with(
        &self,
        game: (u32, u32),
        from: (f64, f64),
        to: (f64, f64),
        right: bool,
        before_down: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        self.preflight()?;
        let (down, dragged, up, button, steps, step_ms) = if right {
            (
                RIGHT_MOUSE_DOWN,
                RIGHT_MOUSE_DRAGGED,
                RIGHT_MOUSE_UP,
                RIGHT_BUTTON,
                24,
                30,
            )
        } else {
            (
                LEFT_MOUSE_DOWN,
                LEFT_MOUSE_DRAGGED,
                LEFT_MOUSE_UP,
                LEFT_BUTTON,
                12,
                16,
            )
        };
        let content = self.verified_content(game)?;
        let a = client_point(content, from.0, from.1)?;
        let b = client_point(content, to.0, to.1)?;
        let post = |kind: u32, point: Point| -> Result<()> {
            // SAFETY: a null source is allowed; the event is released after posting.
            unsafe {
                let event = CGEventCreateMouseEvent(std::ptr::null(), kind, point, button);
                if event.is_null() {
                    return Err(Error::new("input_unavailable", "Mouse event unavailable"));
                }
                let ready = if kind == RIGHT_MOUSE_UP || kind == LEFT_MOUSE_UP {
                    Ok(()) // Release cleanup is never suppressed by occlusion.
                } else {
                    self.point_preflight(point)
                };
                if ready.is_ok() {
                    CGEventPost(HID_EVENT_TAP, event);
                }
                CFRelease(event);
                ready?;
            }
            Ok(())
        };
        drag_sequence(
            a,
            b,
            (down, dragged, up),
            steps,
            step_ms,
            || self.preflight(),
            before_down,
            post,
            std::thread::sleep,
        )
    }
    /// One vertical scroll-wheel step (pixel units, positive scrolls up) with the
    /// cursor at a game-logical point, after a fresh front-most check.
    pub fn scroll(&self, game: (u32, u32), at: (f64, f64), pixels: i32) -> Result<()> {
        let point = client_point(self.verified_content(game)?, at.0, at.1)?;
        // SAFETY: a null source is allowed; events are released after posting.
        unsafe {
            let moved = CGEventCreateMouseEvent(std::ptr::null(), MOUSE_MOVED, point, LEFT_BUTTON);
            if moved.is_null() {
                return Err(Error::new("input_unavailable", "Mouse event unavailable"));
            }
            let ready = self.point_preflight(point);
            if ready.is_ok() {
                CGEventPost(HID_EVENT_TAP, moved);
            }
            CFRelease(moved);
            ready?;
            // Zero pixels is a hover: no wheel event at all. A zero-delta wheel over the map
            // closed the open game menu before the Save click (v65c frame bursts, 23 Nov 2026:
            // menu drawn at 0.50 s, gone at 0.82 s with the cursor still at the hover point).
            if pixels == 0 {
                crate::phase::sleep(std::time::Duration::from_millis(120));
                return Ok(());
            }
            crate::phase::sleep(std::time::Duration::from_millis(60));
            self.preflight()?;
            let wheel = CGEventCreateScrollWheelEvent(std::ptr::null(), 0, 1, pixels);
            if wheel.is_null() {
                return Err(Error::new("input_unavailable", "Scroll event unavailable"));
            }
            let ready = self.point_preflight(point);
            if ready.is_ok() {
                CGEventPost(HID_EVENT_TAP, wheel);
            }
            CFRelease(wheel);
            ready?;
        }
        crate::phase::sleep(std::time::Duration::from_millis(120));
        Ok(())
    }
    /// `count` wheel events in one quick flick at a point: the game eases them into one
    /// continuous camera movement (one wheel event zooms about 10%).
    pub fn scroll_burst(
        &self,
        game: (u32, u32),
        at: (f64, f64),
        pixels: i32,
        count: u32,
    ) -> Result<()> {
        let point = client_point(self.verified_content(game)?, at.0, at.1)?;
        // SAFETY: a null source is allowed; events are released after posting.
        unsafe {
            let moved = CGEventCreateMouseEvent(std::ptr::null(), MOUSE_MOVED, point, LEFT_BUTTON);
            if moved.is_null() {
                return Err(Error::new("input_unavailable", "Mouse event unavailable"));
            }
            let ready = self.point_preflight(point);
            if ready.is_ok() {
                CGEventPost(HID_EVENT_TAP, moved);
            }
            CFRelease(moved);
            ready?;
            crate::phase::sleep(std::time::Duration::from_millis(40));
            self.preflight()?;
            for _ in 0..count.min(64) {
                let wheel = CGEventCreateScrollWheelEvent(std::ptr::null(), 0, 1, pixels);
                if wheel.is_null() {
                    return Err(Error::new("input_unavailable", "Scroll event unavailable"));
                }
                let ready = self.point_preflight(point);
                if ready.is_ok() {
                    CGEventPost(HID_EVENT_TAP, wheel);
                }
                CFRelease(wheel);
                ready?;
                crate::phase::sleep(std::time::Duration::from_millis(8));
            }
        }
        crate::phase::sleep(std::time::Duration::from_millis(250));
        Ok(())
    }
    /// One key press by ANSI virtual code (digits for the Find view).
    pub fn press_code(&self, code: u16) -> Result<()> {
        self.press_raw(code)
    }
    /// One key press with Shift held (capital letters and shifted symbols in a text box),
    /// after a fresh front-most check. Shift goes down and up through modifier
    /// (flags-changed) events, the way the game reads it; it is always released.
    pub fn press_shifted(&self, code: u16) -> Result<()> {
        self.press_modified(code, 56, 0x2_0002)
    }
    /// One key press with (left) Option held, the same way as `press_shifted` (dead keys of
    /// the US layout: Option+U then a vowel is an umlaut, Option+S is the sharp s).
    pub fn press_option(&self, code: u16) -> Result<()> {
        self.press_modified(code, 58, 0x8_0020)
    }
    /// One key press with (left) Control held, the same way as `press_shifted`.
    /// HOI4 1.19.4 moved the Find view to Ctrl+F (`interface/mapmodes_interface.gui`).
    pub fn press_control(&self, code: u16) -> Result<()> {
        self.press_modified(code, 59, 0x4_0001)
    }
    fn press_modified(&self, code: u16, modifier_key: u16, modifier_flags: u64) -> Result<()> {
        const FLAGS_CHANGED: u32 = 12;
        // A chord the system reserves never reaches the game and can stop it (Control+F2 put
        // the app into menu tracking, bu4e 29 Nov 2026): refuse before any event.
        if let Some(why) = key_hazards::reserved(code, modifier_flags, user_hotkeys()) {
            return Err(Error::new("input_reserved_chord", why));
        }
        self.preflight()?;
        let pause = |ms: u64| crate::phase::sleep(std::time::Duration::from_millis(ms));
        // SAFETY: a null source is allowed; every event is released after posting.
        unsafe {
            let modifier = |down: bool| -> Result<()> {
                let event = CGEventCreateKeyboardEvent(std::ptr::null(), modifier_key, down);
                if event.is_null() {
                    return Err(Error::new(
                        "input_unavailable",
                        "Modifier event unavailable",
                    ));
                }
                CGEventSetType(event, FLAGS_CHANGED);
                CGEventSetFlags(event, if down { modifier_flags } else { 0 });
                CGEventPost(HID_EVENT_TAP, event);
                CFRelease(event);
                Ok(())
            };
            modifier(true)?;
            pause(80);
            let result = (|| {
                for down in [true, false] {
                    if down {
                        self.preflight()?;
                    }
                    let event = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
                    if event.is_null() {
                        return Err(Error::new("input_unavailable", "Key event unavailable"));
                    }
                    CGEventSetFlags(event, modifier_flags);
                    CGEventPost(HID_EVENT_TAP, event);
                    CFRelease(event);
                    pause(40);
                }
                Ok(())
            })();
            pause(40);
            // Always release the modifier, even when the key failed.
            modifier(false)?;
            // Let the release reach the session state first: a plain key posted at once still
            // carried Shift ("Veneto" was typed as "VE", live 9 Nov 2026).
            pause(40);
            result
        }
    }
    /// One key press (down, then up) after a fresh front-most check.
    pub fn press(&self, key: Key) -> Result<()> {
        self.press_raw(key.code())
    }
    /// One short shortcut with a producer-owned delivery classification. Only
    /// checks/allocation before entering down can positively report NotQueued.
    pub(crate) fn press_once(&self, key: Key) -> key_once::Dispatch {
        self.press_code_once(key.code())
    }
    /// Decimal Find input uses the same once-only producer and unconditional
    /// release. Reject every other character before any native check or event.
    pub(crate) fn press_digit_once(&self, digit: char) -> key_once::Dispatch {
        match find_digit_code(digit) {
            Ok(code) => self.press_code_once(code),
            Err(error) => key_once::Dispatch::NotQueued(error),
        }
    }
    fn press_code_once(&self, code: u16) -> key_once::Dispatch {
        struct Events {
            down: CFTypeRef,
            up: CFTypeRef,
        }
        impl Drop for Events {
            fn drop(&mut self) {
                // SAFETY: each nonnull pointer is independently owned. Freeing
                // an unused pair never posts a release or any other input.
                unsafe {
                    for event in [self.down, self.up] {
                        if !event.is_null() {
                            CFRelease(event);
                        }
                    }
                }
            }
        }
        impl key_once::Pair for Events {
            fn down(&mut self) -> Result<()> {
                // SAFETY: allocated/configured pair; the sequence has just
                // rechecked ownership, the original binding and idle input.
                unsafe {
                    CGEventPost(HID_EVENT_TAP, self.down);
                }
                Ok(()) // CGEventPost returns no delivery acknowledgement.
            }
            fn up(&mut self) -> Result<()> {
                // SAFETY: release was allocated before down. Cleanup deliberately
                // does not recheck a now-expired lease or foreground window.
                unsafe {
                    CGEventPost(HID_EVENT_TAP, self.up);
                }
                Ok(())
            }
        }
        key_once::dispatch(
            || self.confirm_input_idle(),
            || {
                // SAFETY: null event sources are permitted; Events owns both
                // results, including any partial allocation on failure.
                let events = unsafe {
                    Events {
                        down: CGEventCreateKeyboardEvent(std::ptr::null(), code, true),
                        up: CGEventCreateKeyboardEvent(std::ptr::null(), code, false),
                    }
                };
                if events.down.is_null() || events.up.is_null() {
                    return Err(Error::new(
                        "input_unavailable",
                        "Complete key event pair unavailable",
                    ));
                }
                // A null source can inherit allocation-time modifiers. Zero
                // them before the sequence's final idle/original-binding check.
                unsafe {
                    CGEventSetFlags(events.down, 0);
                    CGEventSetFlags(events.up, 0);
                }
                Ok(events)
            },
            std::thread::sleep,
        )
    }
    fn press_raw(&self, code: u16) -> Result<()> {
        self.preflight()?;
        // A modifier left down in the session turns a plain key into a chord: Fn+Q opens Quick
        // Note and steals focus; Control+F2 moves the keyboard focus to the menu bar, the app's
        // main thread then sits in menu tracking and the game clock stops (bu4e, 29 Nov 2026:
        // the navy map-mode key). Release what is left down; refuse when it stays.
        release_stray_modifiers()?;
        for down in [true, false] {
            if down {
                self.preflight()?;
            }
            // SAFETY: a null source is allowed; the event is released after posting.
            unsafe {
                let event = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
                if event.is_null() {
                    return Err(Error::new("input_unavailable", "Key event unavailable"));
                }
                // A null source can give the event the session's modifiers: a plain key carries
                // none of the four chord modifiers (the system's own Fn bit of a function key
                // stays).
                CGEventSetFlags(event, plain_key_flags(CGEventGetFlags(event)));
                CGEventPost(HID_EVENT_TAP, event);
                CFRelease(event);
            }
            crate::phase::sleep(std::time::Duration::from_millis(25));
        }
        Ok(())
    }
}

/// The flags of a plain key event: the event's own flags without the four chord modifiers and
/// their left/right device bits.
fn plain_key_flags(flags: u64) -> u64 {
    flags & !(key_hazards::MODIFIERS | key_hazards::DEVICE_MODIFIER_BITS)
}
/// Modifier keys (flag bit, left and right key codes) a plain key must not carry.
const STRAY_MODIFIERS: [(u64, [u16; 2]); 5] = [
    (key_hazards::SHIFT, [56, 60]),
    (key_hazards::CONTROL, [59, 62]),
    (key_hazards::OPTION, [58, 61]),
    (key_hazards::COMMAND, [55, 54]),
    (0x80_0000, [63, 63]),
];
/// Release a modifier the session still holds (one of ours whose release was lost) with a
/// flags-changed event per key; a modifier really held by a finger comes back and nothing is
/// sent (`input_modifier_stuck`).
fn release_stray_modifiers() -> Result<()> {
    // SAFETY: no pointers; reads the HID system modifier state.
    let held = |bit: u64| unsafe { CGEventSourceFlagsState(1) } & bit != 0;
    let stray: Vec<_> = STRAY_MODIFIERS
        .iter()
        .filter(|(bit, _)| held(*bit))
        .collect();
    if stray.is_empty() {
        return Ok(());
    }
    for (_, keys) in &stray {
        for key in keys {
            // SAFETY: a null source is allowed; the event is released after posting.
            unsafe {
                let event = CGEventCreateKeyboardEvent(std::ptr::null(), *key, false);
                if !event.is_null() {
                    CGEventSetType(event, 12);
                    CGEventSetFlags(event, 0);
                    CGEventPost(HID_EVENT_TAP, event);
                    CFRelease(event);
                }
            }
        }
    }
    crate::phase::sleep(std::time::Duration::from_millis(150));
    if let Some((bit, _)) = stray.iter().find(|(bit, _)| held(*bit)) {
        return Err(Error::new(
            "input_modifier_stuck",
            format!("A modifier (flag 0x{bit:x}) is held or stuck; no key was sent"),
        ));
    }
    Ok(())
}
/// The chords the user's own system settings reserve, read once from the user's
/// `com.apple.symbolichotkeys` preferences (a read of the user's settings; nothing is changed).
/// Empty when unreadable: the class rules of `key_hazards` still hold.
fn user_hotkeys() -> &'static [key_hazards::Chord] {
    static CHORDS: std::sync::OnceLock<Vec<key_hazards::Chord>> = std::sync::OnceLock::new();
    CHORDS.get_or_init(|| {
        use std::process::{Command, Stdio};
        let read = || -> Option<serde_json::Value> {
            let exported = Command::new("/usr/bin/defaults")
                .args(["export", "com.apple.symbolichotkeys", "-"])
                .stderr(Stdio::null())
                .output()
                .ok()?;
            if !exported.status.success() {
                return None;
            }
            let mut convert = Command::new("/usr/bin/plutil")
                .args(["-convert", "json", "-o", "-", "-"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            {
                use std::io::Write;
                convert.stdin.take()?.write_all(&exported.stdout).ok()?;
            }
            let out = convert.wait_with_output().ok()?;
            serde_json::from_slice(&out.stdout).ok()
        };
        read()
            .map(|prefs| key_hazards::parse_symbolic_hotkeys(&prefs))
            .unwrap_or_default()
    })
}

impl MacKeys<'static> {
    /// Retain the exact opened process for the controller/worker lifetime.
    pub fn bind_owned(process: std::sync::Arc<dyn Process + Send + Sync>) -> Result<Self> {
        // A server started while another window is in front waits for the game to come to the
        // front instead of exiting (gr6, 16 Nov 2026: the server exited at start with
        // input_target_not_frontmost and the run needed a manual restart). Nothing is sent
        // while it waits; after two minutes the refusal stands.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        let mut said = false;
        let (pid, geometry, window) = loop {
            match MacKeys::bind(process.as_ref()) {
                Ok(bound) => break (bound.pid, bound.geometry, bound.window),
                Err(e)
                    if e.code == "input_target_not_frontmost"
                        && std::time::Instant::now() < deadline =>
                {
                    if !said {
                        eprintln!(
                            "waiting for the game window to be in front (click the game); no input is sent until it is"
                        );
                        said = true;
                    }
                    crate::phase::sleep(std::time::Duration::from_millis(1000));
                }
                Err(e) => return Err(e),
            }
        };
        Ok(Self {
            pid,
            process: ProcessBinding::Owned(process),
            geometry,
            window,
            input_guards: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_shown_dock_is_waited_out_from_the_window_middle_and_other_refusals_stay() {
        use std::cell::RefCell;
        let rest = Point { x: 960.0, y: 600.0 };
        let point = Point { x: 5.0, y: 900.0 };
        let occluded = || Err(Error::new("input_point_occluded", "Dock"));
        // The Dock hides on the third look: the pointer rests in the middle, returns, checks.
        let moves = RefCell::new(Vec::new());
        let mut looks = vec![true, true, false].into_iter();
        let result = dock_retry(
            occluded(),
            || Ok(looks.next().unwrap_or(false)),
            |p| {
                moves.borrow_mut().push((p.x, p.y));
                Ok(())
            },
            |_| {},
            (rest, point),
            || Ok(()),
        );
        assert!(result.is_ok());
        assert_eq!(*moves.borrow(), vec![(960.0, 600.0), (5.0, 900.0)]);
        // A Dock that never hides keeps the refusal and the pointer is not sent back.
        let moves = RefCell::new(Vec::new());
        let result = dock_retry(
            occluded(),
            || Ok(true),
            |p| {
                moves.borrow_mut().push((p.x, p.y));
                Ok(())
            },
            |_| {},
            (rest, point),
            || Ok(()),
        );
        assert_eq!(result.unwrap_err().code, "input_point_occluded");
        assert_eq!(moves.borrow().len(), 1);
        // Another window, or another refusal, moves nothing.
        for first in [
            occluded(),
            Err(Error::new("input_target_not_frontmost", "x")),
        ] {
            let dock = first
                .as_ref()
                .is_err_and(|e| e.code == "input_target_not_frontmost");
            let result = dock_retry(
                first,
                || Ok(dock),
                |_| panic!("no move"),
                |_| {},
                (rest, point),
                || Ok(()),
            );
            assert!(result.is_err());
        }
    }
    #[test]
    fn a_transient_window_is_waited_out_about_ten_seconds_and_a_real_one_ends_the_wait() {
        use std::cell::{Cell, RefCell};
        let rest = Point { x: 960.0, y: 600.0 };
        let point = Point {
            x: 1043.0,
            y: 474.0,
        };
        let banner = || {
            Err(Error::new(
                "input_point_occluded",
                "Window 32 owned by PID 679 at level 23 covers the pointer target \
                 (transient: a Notification Center banner; it leaves by itself)",
            ))
        };
        // a banner over the point, no Dock: looked at again until it has gone, then the point
        // passes; the pointer rests in the middle between the looks
        let looks = Cell::new(0);
        let moves = RefCell::new(Vec::new());
        let result = dock_retry(
            banner(),
            || Ok(false),
            |p| {
                moves.borrow_mut().push((p.x, p.y));
                Ok(())
            },
            |_| {},
            (rest, point),
            || {
                looks.set(looks.get() + 1);
                if looks.get() < 3 {
                    banner()
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.is_ok());
        assert_eq!(looks.get(), 3);
        assert_eq!(moves.borrow().last(), Some(&(1043.0, 474.0)));
        // the Dock revealed for longer than the old 1.5 s (bu193fd): waited up to ten seconds
        let waited = Cell::new(std::time::Duration::ZERO);
        let mut shown = 0;
        let result = dock_retry(
            Err(Error::new(
                "input_point_occluded",
                "Window 11 owned by PID 440",
            )),
            || {
                shown += 1;
                Ok(shown <= 30)
            },
            |_| Ok(()),
            |d| waited.set(waited.get() + d),
            (rest, point),
            || Ok(()),
        );
        assert!(result.is_ok());
        assert!(waited.get() > std::time::Duration::from_secs(5));
        // a banner that stays is refused after about ten seconds, the click never sent
        let waited = Cell::new(std::time::Duration::ZERO);
        let result = dock_retry(
            banner(),
            || Ok(false),
            |_| Ok(()),
            |d| waited.set(waited.get() + d),
            (rest, point),
            banner,
        );
        let e = result.unwrap_err();
        assert_eq!(e.code, "input_point_occluded");
        assert!(
            e.message.contains("still covered after 10 s"),
            "{}",
            e.message
        );
        assert!(waited.get() >= std::time::Duration::from_secs(10));
        assert!(waited.get() < std::time::Duration::from_secs(12));
        // the banner gone but another application's window over the point: refused at once
        let looks = Cell::new(0);
        let result = dock_retry(
            banner(),
            || Ok(false),
            |_| Ok(()),
            |_| {},
            (rest, point),
            || {
                looks.set(looks.get() + 1);
                Err(Error::new(
                    "input_point_occluded",
                    "Window 3670 owned by PID 31316 at level 3 covers the pointer target",
                ))
            },
        );
        assert!(result.unwrap_err().message.contains("3670"));
        assert_eq!(looks.get(), 1);
    }
    #[test]
    fn drag_cancellation_releases_at_last_point_and_sends_no_further_motion() {
        use std::cell::RefCell;
        let a = Point { x: 10.0, y: 20.0 };
        // long enough for all 4 steps (one dragged event per ~48 px)
        let b = Point { x: 210.0, y: 220.0 };
        for failing_check in 1..=7 {
            let sent = RefCell::new(Vec::new());
            let mut checks = 0;
            let result = drag_sequence(
                a,
                b,
                (LEFT_MOUSE_DOWN, LEFT_MOUSE_DRAGGED, LEFT_MOUSE_UP),
                4,
                0,
                || {
                    checks += 1;
                    if checks == failing_check {
                        Err(Error::new("action_deadline", "fixture"))
                    } else {
                        Ok(())
                    }
                },
                || Ok(()),
                |kind, p| {
                    sent.borrow_mut().push((kind, p));
                    Ok(())
                },
                |_| {},
            );
            assert_eq!(result.unwrap_err().code, "action_deadline");
            let sent = sent.into_inner();
            if failing_check <= 3 {
                assert!(!sent.iter().any(|(k, _)| *k == LEFT_MOUSE_DOWN));
            } else {
                let release = sent.last().unwrap();
                assert_eq!(release.0, LEFT_MOUSE_UP);
                assert_eq!(release.1, sent[sent.len() - 2].1);
            }
            assert_eq!(checks, failing_check);
        }
    }
    #[test]
    fn drag_transport_failure_attempts_release_and_preserves_original_cause() {
        let a = Point { x: 1.0, y: 2.0 };
        let b = Point { x: 5.0, y: 6.0 };
        let mut sent = Vec::new();
        let result = drag_sequence(
            a,
            b,
            (RIGHT_MOUSE_DOWN, RIGHT_MOUSE_DRAGGED, RIGHT_MOUSE_UP),
            4,
            0,
            || Ok(()),
            || Ok(()),
            |kind, p| {
                sent.push((kind, p));
                if kind == RIGHT_MOUSE_DRAGGED {
                    Err(Error::new("fixture_motion", "failed"))
                } else if kind == RIGHT_MOUSE_UP {
                    Err(Error::new("fixture_release", "failed"))
                } else {
                    Ok(())
                }
            },
            |_| {},
        );
        assert_eq!(result.unwrap_err().code, "fixture_motion");
        assert_eq!(sent.last(), Some(&(RIGHT_MOUSE_UP, a)));
    }
    #[test]
    fn drag_origin_check_runs_after_settle_and_refuses_down_on_change() {
        use std::cell::RefCell;
        let trace = RefCell::new(Vec::new());
        let p = Point { x: 1.0, y: 2.0 };
        let result = drag_sequence(
            p,
            p,
            (LEFT_MOUSE_DOWN, LEFT_MOUSE_DRAGGED, LEFT_MOUSE_UP),
            2,
            0,
            || {
                trace.borrow_mut().push("scope");
                Ok(())
            },
            || {
                trace.borrow_mut().push("origin");
                Err(Error::new("focus_state_changed", "fixture"))
            },
            |kind, _| {
                assert_eq!(kind, MOUSE_MOVED);
                trace.borrow_mut().push("move");
                Ok(())
            },
            |_| trace.borrow_mut().push("settle"),
        );
        assert_eq!(result.unwrap_err().code, "focus_state_changed");
        assert_eq!(
            trace.into_inner(),
            ["scope", "move", "settle", "scope", "origin"]
        );
    }
    #[test]
    fn drag_origin_is_not_rechecked_during_intended_motion_and_failed_down_releases() {
        let p = Point { x: 1.0, y: 2.0 };
        for fail in [false, true] {
            let mut origins = 0;
            let mut sent = vec![];
            let result = drag_sequence(
                p,
                p,
                (LEFT_MOUSE_DOWN, LEFT_MOUSE_DRAGGED, LEFT_MOUSE_UP),
                2,
                0,
                || Ok(()),
                || {
                    origins += 1;
                    Ok(())
                },
                |kind, _| {
                    sent.push(kind);
                    if fail && kind == LEFT_MOUSE_DOWN {
                        Err(Error::new("fixture_down", "unknown delivery"))
                    } else {
                        Ok(())
                    }
                },
                |_| {},
            );
            assert_eq!(origins, 1);
            assert_eq!(sent.last(), Some(&LEFT_MOUSE_UP));
            if fail {
                assert_eq!(result.unwrap_err().code, "fixture_down");
                assert!(!sent.contains(&LEFT_MOUSE_DRAGGED));
            } else {
                result.unwrap();
                assert_eq!(sent.iter().filter(|k| **k == LEFT_MOUSE_DRAGGED).count(), 2);
            }
        }
    }
    struct NoReads {
        id: crate::platform::Identity,
    }
    impl crate::memory::ReadMemory for NoReads {
        fn read(&self, _: u64, _: usize) -> Result<Vec<u8>> {
            panic!("Guard must run before native geometry read")
        }
    }
    impl Process for NoReads {
        fn check(&self) -> Result<()> {
            panic!("Guard must run before native process check")
        }
        fn image_base(&self) -> u64 {
            0x100000000
        }
        fn identity(&self) -> Option<&crate::platform::Identity> {
            Some(&self.id)
        }
    }
    #[test]
    fn nested_input_guards_preserve_original_fence_before_any_platform_work() {
        let process = NoReads {
            id: crate::platform::Identity {
                pid: 123,
                start_ticks: "1.000001".into(),
                exe: "/fixture".into(),
                uid: 501,
            },
        };
        let keys = MacKeys {
            pid: 123,
            process: ProcessBinding::Borrowed(&process),
            geometry: Geometry {
                objects: [0; 10],
                physical: [1920, 1080],
                logical: [1920, 1080],
                scale: 1.0,
                client: [0, 81, 1920, 1080],
                flags: 0x606,
            },
            window: Window {
                id: 7,
                owner: 123,
                bounds: Rect::default(),
            },
            input_guards: Vec::new(),
        };
        let expired = || Err(Error::new("action_deadline", "Original deadline"));
        let later = || panic!("Nested guard must not replace the original deadline");
        let first = keys.guarded(&process, &expired).unwrap();
        let nested = first.guarded(&process, &later).unwrap();
        assert_eq!(nested.preflight().unwrap_err().code, "action_deadline");
        let mut different = NoReads {
            id: process.id.clone(),
        };
        different.id.start_ticks = "2.000001".into();
        assert_eq!(
            keys.guarded(&different, &expired).err().unwrap().code,
            "ownership_changed"
        );
    }
    #[test]
    fn keys_map_to_stationary_virtual_codes() {
        assert_eq!(
            [Key::Pause, Key::Faster, Key::Slower].map(Key::code),
            [49, 69, 78]
        );
    }
    #[test]
    fn letters_map_to_ansi_codes() {
        assert_eq!(Key::letter('a').unwrap().code(), 0);
        assert_eq!(Key::letter('t').unwrap().code(), 17);
        assert_eq!(Key::letter('z').unwrap().code(), 6);
        assert!(Key::letter('A').is_err());
    }
    #[test]
    fn exact_native_content_requires_one_matching_frontmost_os_window() {
        let client = Rect {
            origin: Point { x: 0.0, y: 81.0 },
            size: Point {
                x: 1920.0,
                y: 1080.0,
            },
        };
        let w = Window {
            id: 7,
            owner: 123,
            bounds: Rect {
                origin: Point { x: 0.0, y: 53.0 },
                size: Point {
                    x: 1920.0,
                    y: 1108.0,
                },
            },
        };
        assert_eq!(select_window(123, client, &[w]).unwrap(), w);
        assert_eq!(
            client_point(client, 10.0, 20.0).unwrap(),
            Point { x: 10.0, y: 101.0 }
        );
        assert!(client_point(client, 1920.0, 0.0).is_err());
        assert!(select_window(124, client, &[w]).is_err());
        assert!(select_window(123, client, &[w, Window { id: 8, ..w }]).is_err());
        assert!(select_window(123, client, &[Window { owner: 9, ..w }, w]).is_err());
        assert!(select_window(
            123,
            client,
            &[Window {
                bounds: Rect {
                    origin: Point { x: 1.0, y: 53.0 },
                    ..w.bounds
                },
                ..w
            }]
        )
        .is_err());
        assert!(select_window(
            123,
            client,
            &[Window {
                bounds: Rect {
                    size: Point { x: 960.0, y: 568.0 },
                    ..w.bounds
                },
                ..w
            }]
        )
        .is_err());
        let indicator = Window {
            id: 8,
            owner: 123,
            bounds: Rect {
                origin: Point { x: 10.0, y: 57.0 },
                size: Point { x: 66.0, y: 20.0 },
            },
        };
        assert_eq!(select_window(123, client, &[indicator, w]).unwrap(), w);
        assert!(select_window(
            123,
            client,
            &[
                Window {
                    owner: 9,
                    ..indicator
                },
                w
            ]
        )
        .is_err());
        for (x, y, width, height) in [
            (10.0, 61.1, 66.0, 20.0),
            (10.0, 500.0, 66.0, 20.0),
            (-1.0, 57.0, 66.0, 20.0),
            (10.0, 57.0, 0.0, 20.0),
            (f64::NAN, 57.0, 66.0, 20.0),
        ] {
            let cover = Window {
                bounds: Rect {
                    origin: Point { x, y },
                    size: Point {
                        x: width,
                        y: height,
                    },
                },
                ..indicator
            };
            assert!(select_window(123, client, &[cover, w]).is_err());
        }
        let stale_client = Rect {
            origin: Point { x: 0.0, y: 82.0 },
            ..client
        };
        assert!(select_window(123, stale_client, &[w]).is_err());
    }
    #[test]
    fn window_list_query_is_safe_without_permissions() {
        // The owner may be any app (or none); the query itself must not fail.
        let _ = frontmost_window_owner().unwrap();
    }
}

#[cfg(test)]
mod click_cleanup_tests {
    use super::*;
    #[test]
    fn checked_click_validates_after_move_and_never_posts_down_after_refusal() {
        use std::cell::RefCell;
        for refuse in [false, true] {
            let trace = RefCell::new(Vec::new());
            let result = click_sequence_checked(
                Point { x: 10.0, y: 20.0 },
                (LEFT_MOUSE_DOWN, LEFT_MOUSE_UP),
                || {
                    trace.borrow_mut().push("check");
                    Ok(())
                },
                || {
                    trace.borrow_mut().push("target");
                    if refuse {
                        Err(Error::new("target_changed", "fixture"))
                    } else {
                        Ok(())
                    }
                },
                |kind, _| {
                    trace.borrow_mut().push(match kind {
                        MOUSE_MOVED => "move",
                        LEFT_MOUSE_DOWN => "down",
                        LEFT_MOUSE_UP => "up",
                        _ => panic!(),
                    });
                    Ok(())
                },
                |_| trace.borrow_mut().push("wait"),
            );
            let trace = trace.into_inner();
            assert_eq!(&trace[..5], &["check", "move", "wait", "check", "target"]);
            if refuse {
                assert_eq!(trace.len(), 5);
                assert_eq!(result.unwrap_err().code, "target_changed");
            } else {
                result.unwrap();
                assert_eq!(&trace[5..], &["check", "down", "wait", "up", "wait"]);
            }
        }
    }
    #[test]
    fn point_guard_runs_after_control_reads_and_cannot_suppress_release() {
        use crate::platform::mouse_occlusion::{require_target, Window};
        use std::cell::{Cell, RefCell};
        let game = Window {
            id: 1,
            owner: 10,
            layer: 0,
            bounds: [0.0, 0.0, 100.0, 100.0],
            alpha: 1.0,
            onscreen: true,
            owner_name: None,
            name: None,
        };
        let cover = Window {
            id: 2,
            owner: 20,
            layer: 3,
            ..game.clone()
        };
        for stage in [0, 1, 2] {
            let occluded = Cell::new(stage == 0);
            let posted = RefCell::new(Vec::new());
            let result = click_sequence_checked(
                Point { x: 10.0, y: 20.0 },
                (LEFT_MOUSE_DOWN, LEFT_MOUSE_UP),
                || {
                    let windows = if occluded.get() {
                        vec![cover.clone(), game.clone()]
                    } else {
                        vec![game.clone()]
                    };
                    require_target([10.0, 20.0], 1, 10, game.bounds, &windows, None)
                },
                || {
                    if stage == 1 {
                        occluded.set(true);
                    } // Overlay appears during the arbitrary control/read callback.
                    Ok(())
                },
                |kind, _| {
                    posted.borrow_mut().push(kind);
                    if kind == LEFT_MOUSE_DOWN {
                        occluded.set(true);
                    } // New obstruction cannot suppress mandatory up.
                    Ok(())
                },
                |_| {},
            );
            let posted = posted.into_inner();
            match stage {
                0 => {
                    assert_eq!(result.unwrap_err().code, "input_point_occluded");
                    assert!(posted.is_empty());
                }
                1 => {
                    assert_eq!(result.unwrap_err().code, "input_point_occluded");
                    assert_eq!(posted, vec![MOUSE_MOVED]);
                }
                _ => {
                    result.unwrap();
                    assert_eq!(posted, vec![MOUSE_MOVED, LEFT_MOUSE_DOWN, LEFT_MOUSE_UP]);
                }
            }
        }
    }
    #[test]
    fn original_deadline_is_rechecked_after_before_down_reads() {
        use std::cell::Cell;
        let expired = Cell::new(false);
        let mut posted = Vec::new();
        let result = click_sequence_checked(
            Point { x: 10.0, y: 20.0 },
            (LEFT_MOUSE_DOWN, LEFT_MOUSE_UP),
            || {
                if expired.get() {
                    Err(Error::new("action_deadline", "fixture"))
                } else {
                    Ok(())
                }
            },
            || {
                expired.set(true);
                Ok(())
            },
            |kind, _| {
                posted.push(kind);
                Ok(())
            },
            |_| {},
        );
        assert_eq!(result.unwrap_err().code, "action_deadline");
        assert_eq!(posted, vec![MOUSE_MOVED]);
    }
    #[test]
    fn stop_after_settle_prevents_down_and_all_later_motion() {
        let mut checks = 0;
        let mut sent = vec![];
        let result = click_sequence(
            Point { x: 10., y: 20. },
            LEFT_MOUSE_DOWN,
            LEFT_MOUSE_UP,
            || {
                checks += 1;
                if checks == 2 {
                    Err(Error::new("session_closed", "Generated stop"))
                } else {
                    Ok(())
                }
            },
            |kind, _| {
                sent.push(kind);
                Ok(())
            },
            |_| {},
        );
        assert_eq!(result.unwrap_err().code, "session_closed");
        assert_eq!(sent, vec![MOUSE_MOVED]);
    }
    #[test]
    fn possible_down_failure_and_release_failure_still_attempt_cleanup() {
        for fail_down in [true, false] {
            let mut sent = vec![];
            let mut first_release = true;
            let result = click_sequence(
                Point { x: 10., y: 20. },
                LEFT_MOUSE_DOWN,
                LEFT_MOUSE_UP,
                || Ok(()),
                |kind, _| {
                    sent.push(kind);
                    if fail_down && kind == LEFT_MOUSE_DOWN {
                        return Err(Error::new("down_failed", "Generated possible input"));
                    }
                    if kind == LEFT_MOUSE_UP && first_release {
                        first_release = false;
                        return Err(Error::new("release_failed", "Generated allocation failure"));
                    }
                    Ok(())
                },
                |_| {},
            );
            assert_eq!(
                result.unwrap_err().code,
                if fail_down {
                    "down_failed"
                } else {
                    "release_failed"
                }
            );
            assert_eq!(
                sent,
                vec![MOUSE_MOVED, LEFT_MOUSE_DOWN, LEFT_MOUSE_UP, LEFT_MOUSE_UP]
            );
        }
    }
}

#[cfg(test)]
mod find_digit_tests {
    use super::*;
    #[test]
    fn ansi_find_digits_are_exact_and_other_characters_refuse_before_input() {
        let codes: Vec<_> = "0123456789"
            .chars()
            .map(|v| find_digit_code(v).unwrap())
            .collect();
        assert_eq!(codes, vec![29, 18, 19, 20, 21, 23, 22, 26, 28, 25]);
        for c in ['f', '\n', ' ', '４', 'é'] {
            assert_eq!(find_digit_code(c).unwrap_err().code, "invalid_arguments");
        }
    }
}

impl GameInput for MacKeys<'_> {
    fn capture(&self, game: (u32, u32)) -> Result<Capture> {
        let _phase = crate::phase::enter("input.capture");
        MacKeys::capture(self, game)
    }
    fn preflight(&self) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.preflight");
        MacKeys::preflight(self)
    }
    fn confirm_input_idle(&self) -> Result<()> {
        let _phase = crate::phase::enter("input.preflight");
        MacKeys::confirm_input_idle(self)
    }
    fn click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.click");
        MacKeys::click(self, game, x, y)
    }
    fn click_checked(
        &self,
        game: (u32, u32),
        x: f64,
        y: f64,
        before_down: &dyn Fn() -> Result<()>,
    ) -> Result<Point> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.click");
        MacKeys::click_checked(self, game, x, y, before_down)
    }
    fn confirm_cursor_at(&self, game: (u32, u32), x: f64, y: f64) -> Result<()> {
        let _phase = crate::phase::enter("input.preflight");
        MacKeys::confirm_cursor_at(self, game, x, y)
    }
    fn drag(&self, game: (u32, u32), from: (f64, f64), to: (f64, f64)) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.drag");
        MacKeys::drag(self, game, from, to)
    }
    fn drag_checked(
        &self,
        game: (u32, u32),
        from: (f64, f64),
        to: (f64, f64),
        before_down: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.drag");
        MacKeys::drag_checked(self, game, from, to, before_down)
    }
    fn shift_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.click");
        MacKeys::shift_click(self, game, x, y)
    }
    fn ctrl_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.click");
        MacKeys::ctrl_click(self, game, x, y)
    }
    fn cmd_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.click");
        MacKeys::cmd_click(self, game, x, y)
    }
    fn right_click(&self, game: (u32, u32), x: f64, y: f64) -> Result<Point> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.click");
        MacKeys::right_click(self, game, x, y)
    }
    fn right_drag(&self, game: (u32, u32), from: (f64, f64), to: (f64, f64)) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.drag");
        MacKeys::right_drag(self, game, from, to)
    }
    fn right_drag_path(&self, game: (u32, u32), points: &[(f64, f64)]) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.drag");
        MacKeys::right_drag_path(self, game, points)
    }
    fn drag_path(&self, game: (u32, u32), points: &[(f64, f64)]) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.drag");
        MacKeys::drag_path(self, game, points)
    }
    fn scroll(&self, game: (u32, u32), at: (f64, f64), pixels: i32) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.scroll");
        MacKeys::scroll(self, game, at, pixels)
    }
    fn scroll_burst(
        &self,
        game: (u32, u32),
        at: (f64, f64),
        pixels: i32,
        count: u32,
    ) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.scroll");
        MacKeys::scroll_burst(self, game, at, pixels, count)
    }
    fn press_code(&self, code: u16) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.key");
        MacKeys::press_code(self, code)
    }
    fn press_shifted(&self, code: u16) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.key");
        MacKeys::press_shifted(self, code)
    }
    fn press_control(&self, code: u16) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.key");
        MacKeys::press_control(self, code)
    }
    fn press_option(&self, code: u16) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.key");
        MacKeys::press_option(self, code)
    }
    fn press(&self, key: Key) -> Result<()> {
        crate::image::refuse_ui()?;
        let _phase = crate::phase::enter("input.key");
        MacKeys::press(self, key)
    }
    fn press_once(&self, key: Key) -> key_once::Dispatch {
        let _phase = crate::phase::enter("input.key");
        MacKeys::press_once(self, key)
    }
    fn press_digit_once(&self, digit: char) -> key_once::Dispatch {
        let _phase = crate::phase::enter("input.key");
        MacKeys::press_digit_once(self, digit)
    }
    fn guarded<'a>(
        &'a self,
        process: &'a (dyn Process + Send + Sync),
        check: &'a (dyn Fn() -> Result<()> + Send + Sync),
    ) -> Result<Box<dyn GameInput + 'a>> {
        Ok(Box::new(MacKeys::guarded(self, process, check)?))
    }
}
