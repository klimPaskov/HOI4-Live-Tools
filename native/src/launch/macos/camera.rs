//! hoi4_camera, the spectator camera. ONE owner of the map view: the executor asks
//! for one camera step at the end of every tick (`auto`), and the take engineer directs it for a
//! film (`goto`, `pan`, `enabled:false`). The subject and the hold rule are pure
//! (crate::spectator); this file frames the subject with ordinary player input only: arrow-key
//! pans (as railway::pan_to), the game's Find view of a state (ui::find_state) for a far subject,
//! and one wheel swoop at the screen centre for the zoom (screenmap::zoom_to). No memory write,
//! no pause: wheel, arrows and Find do not touch the clock (the pause guard of call_resolved
//! still checks). The cursor is parked over the top bar's empty middle, where it raises no map
//! tooltip.
//!
//! Cost per tick: nothing while the view is calm (the step returns after a clock check); one
//! camera matrix read when an action ran or every EVAL_EVERY; the battles and armies reads
//! (memory only) at most once per spectator::HOLD_MIN_S, when the held subject may change.
use super::{mapdata, panelkit::GAME, screenmap, ui::read};
use crate::{
    error::{Error, Result},
    platform::{
        game_input::{vk, GameInput},
        Process,
    },
    spectator::{self, Choice, Point, Subject},
};
use serde_json::{json, Map, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(super) const TOOL: &str = "hoi4_camera";
/// Marker string of the change (checked in the binary).
pub(super) const MARKER: &str = "spectator-camera-287";
/// A calm view is looked at again after this long even when no action ran.
const EVAL_EVERY: Duration = Duration::from_secs(6);
/// The subject counts as framed when its centre projects inside this box (game pixels: the
/// open map between the outliner, the army cards and the top bar).
const FRAMED: (f64, f64, f64, f64) = (560.0, 280.0, 1360.0, 800.0);
/// Where a projected point is reached with a few arrow taps (half a frame around FRAMED);
/// farther, the game's Find view glides to the subject's state in one movement.
const ON_SCREEN: (f64, f64, f64, f64) = (160.0, 20.0, 1760.0, 1060.0);
/// Default park point: the top bar's empty middle right of the manpower counters (a 1920x1080
/// game, 1.20.1 top bar). HOI4_CURSOR_PARK=x,y overrides it.
const PARK: (f64, f64) = (1250.0, 20.0);

struct Cam {
    /// None: the environment decides (HOI4_SPECTATOR_CAMERA=off turns it off).
    enabled: Option<bool>,
    held: Option<(Subject, Instant)>,
    last_eval: Option<Instant>,
    /// an action ran since the last step (its input may have moved the view or the cursor)
    touched: bool,
    /// the director holds the view until then
    hold_until: Option<Instant>,
    moves: u64,
    /// ONE OWNER OF THE VIEW: what the executor's last step said (`film`): Some(true) the
    /// spectator camera steps and owns the view between actions; None or Some(false) nobody steps
    /// it, so the input layer owns the view and returns it itself after every side effect
    film: Option<bool>,
}

static CAM: Mutex<Cam> = Mutex::new(Cam {
    enabled: None,
    held: None,
    last_eval: None,
    touched: false,
    hold_until: None,
    moves: 0,
    film: None,
});

fn cam() -> std::sync::MutexGuard<'static, Cam> {
    CAM.lock().unwrap_or_else(|p| p.into_inner())
}

/// Whether the automatic camera is on (default on; HOI4_SPECTATOR_CAMERA=off or a director's
/// enabled:false turns it off).
pub(super) fn auto_on() -> bool {
    auto_on_locked(&cam())
}

/// Whether the spectator camera owns the view between actions: it is on AND the executor steps it
/// (its last step said film). The input layer reads this, never `auto_on` alone: in the stream of
/// 19 Dec the camera was on by default here while the executor never stepped it (no plan or
/// environment asked to film), so map tools skipped their way back for a camera that never came
/// and army orders left the view at unit zoom until some later tool threw it out to 750. Pure but
/// for the camera's state.
pub(super) fn owns_view() -> bool {
    let c = cam();
    view_owner_is_camera(auto_on_locked(&c), c.film)
}

/// The owner rule, pure: the camera owns the view only when it is on and the executor films.
fn view_owner_is_camera(on: bool, film: Option<bool>) -> bool {
    on && film == Some(true)
}

/// What the end-of-tick step does when nobody films: SETTLE. A side effect (an army order's
/// selection zoom, a border click, the Find view) left the camera close in; the view goes back to
/// the one steady overview (`screenmap::restore_zoom`, the strategic height) once the burst of
/// orders is over, never between two orders and never through a window over the map. One
/// `[camera]` row per settle. A calm view (no action since, or already out) sends nothing.
fn settle(process: &dyn Process, keys: &dyn GameInput, hour: Option<i64>) -> Result<Value> {
    let touched = std::mem::replace(&mut cam().touched, false);
    if !touched {
        return Ok(json!({"camera": "settle", "moved": "none"}));
    }
    if let Some(why) = blocked(process) {
        // a window over the map takes the wheel: the next step looks again
        cam().touched = true;
        return Ok(json!({"camera": "settle", "moved": "blocked", "why": why}));
    }
    let started = Instant::now();
    let before = read(process, screenmap::camera_height).ok();
    screenmap::restore_zoom(process, keys)?;
    let after = read(process, screenmap::camera_height).ok();
    let moved = match (before, after) {
        (Some(b), Some(a)) if (a - b).abs() > b * spectator::ZOOM_TOLERANCE => "zoom_out",
        _ => "none",
    };
    if moved != "none" {
        park(keys)?;
    }
    let ms = started.elapsed().as_millis() as u64;
    log(
        hour,
        if moved == "none" {
            "settle_none"
        } else {
            "settle"
        },
        None,
        after.map(|h| (None, h)).as_ref(),
        before.map(|h| (None, h)).as_ref(),
        Some(ms),
    );
    Ok(
        json!({"camera": "settle", "moved": moved, "height_before": before.map(f64::round),
              "height": after.map(f64::round)}),
    )
}

/// Tools that never use the map view (panels and in-process orders): with the camera on, the
/// view is not taken out to the strategic height before them (call_resolved).
pub(super) fn panel_only(name: &str) -> bool {
    const PANEL: [&str; 24] = [
        "hoi4_production",
        "hoi4_research",
        "hoi4_focus",
        "hoi4_decision",
        "hoi4_politics",
        "hoi4_trade",
        "hoi4_auto_import",
        "hoi4_mio",
        "hoi4_doctrine",
        "hoi4_design",
        "hoi4_template",
        "hoi4_event",
        "hoi4_train",
        "hoi4_leader",
        "hoi4_special_project",
        "hoi4_general_trait",
        "hoi4_officer_corps",
        "hoi4_agency",
        "hoi4_operative",
        "hoi4_save",
        "hoi4_map_daynight",
        "hoi4_time",
        "hoi4_volunteer",
        "hoi4_lend_lease",
    ];
    name == TOOL || PANEL.iter().any(|p| name.starts_with(p))
}

fn game_dir(process: &dyn Process) -> Option<std::path::PathBuf> {
    let exe = process.identity()?.exe.clone();
    mapdata::game_dir(&exe).ok()
}

fn state_point(dir: &std::path::Path, state: i32) -> Option<Point> {
    mapdata::state_centers(dir).ok()?.get(&state).copied()
}

fn province_point(dir: &std::path::Path, province: i32) -> Option<Point> {
    mapdata::positions(dir).ok()?.get(&province).copied()
}

/// After an action: the view or the cursor may have moved (the next step looks). 287C: the
/// action's place is no longer a subject ('where orders act' sent the cut9 view to Lazio and the
/// Sahara).
pub(super) fn note_action(_process: &dyn Process, _name: &str, _args: &Value) {
    cam().touched = true;
}

/// What stands over the map now, if anything: an open top-bar panel, an event window, the Find
/// box, Recruit & Deploy, the air wing window. The camera never moves or zooms through one (cut9:
/// the wheel went to the panel and the zoom ran to 50; the view sat under research and event
/// windows); it waits until the executor has closed it.
fn blocked(process: &dyn Process) -> Option<String> {
    read(process, |r, i| {
        let panels = super::panelkit::open_panels(r, i)?;
        if let Some(p) = panels.first() {
            return Ok(Some(format!("panel {p}")));
        }
        if let Some(e) = super::events::open_ids(r, i)?.first() {
            return Ok(Some(format!("event {e}")));
        }
        if super::ui::find_open(r, i)? {
            return Ok(Some("find box".into()));
        }
        if super::deployment::is_open(r, i)? {
            return Ok(Some("recruit and deploy".into()));
        }
        if super::airui::reorg_open(r, i).unwrap_or(false) {
            return Ok(Some("air wing window".into()));
        }
        Ok(None)
    })
    .unwrap_or_else(|e| Some(format!("unreadable: {}", e.code)))
}

/// The capital state of the player (history/countries, mods included): the peace home.
fn capital(process: &dyn Process, dir: &std::path::Path) -> Option<i32> {
    let tag = read(process, |r, i| {
        let g = crate::game::layout(r);
        let index = r.i32(r.u64(i + g.gs_global)? + g.player_tag)?;
        super::states::tag_name(r, i, index)
    })
    .ok()?;
    super::front_plan::read_capitals(dir).get(&tag).copied()
}

fn inside(p: (f64, f64), b: (f64, f64, f64, f64)) -> bool {
    (b.0..b.2).contains(&p.0) && (b.1..b.3).contains(&p.1)
}

/// Where `at` projects now and the camera height.
fn look(process: &dyn Process, at: Point) -> Result<(Option<(f64, f64)>, f64)> {
    read(process, |r, i| {
        Ok((
            screenmap::to_screen(r, i, at.0, at.1)?,
            screenmap::camera_height(r, i)?,
        ))
    })
}

/// One arrow tap (or a pair) towards bringing `p` (or a point behind the camera) into `FRAMED`.
fn tap_towards(keys: &dyn GameInput, p: Option<(f64, f64)>) -> Result<()> {
    let Some((x, y)) = p else {
        return keys.press_code(vk::DOWN);
    };
    let (cx, cy) = ((FRAMED.0 + FRAMED.2) / 2.0, (FRAMED.1 + FRAMED.3) / 2.0);
    if x < FRAMED.0 || (x - cx).abs() > (FRAMED.2 - FRAMED.0) / 2.0 {
        keys.press_code(if x < cx { vk::LEFT } else { vk::RIGHT })?;
    }
    if y < FRAMED.1 || (y - cy).abs() > (FRAMED.3 - FRAMED.1) / 2.0 {
        keys.press_code(if y < cy { vk::UP } else { vk::DOWN })?;
    }
    Ok(())
}

/// Arrow-key pan until `at` is framed, at most `taps` taps `gap` apart. Whether it is framed.
fn pan(
    process: &dyn Process,
    keys: &dyn GameInput,
    at: Point,
    taps: u32,
    gap: Duration,
) -> Result<bool> {
    for _ in 0..taps {
        let (p, _) = look(process, at)?;
        if p.is_some_and(|p| inside(p, FRAMED)) {
            return Ok(true);
        }
        tap_towards(keys, p)?;
        crate::phase::sleep(gap);
    }
    screenmap::wait_camera_still(process, 600);
    Ok(look(process, at)?.0.is_some_and(|p| inside(p, FRAMED)))
}

/// Frame `at` at `height` with ordinary input; returns how ("none" when it already was).
fn frame(
    process: &dyn Process,
    keys: &dyn GameInput,
    at: Point,
    state: Option<i32>,
    height: f64,
) -> Result<&'static str> {
    let _phase = crate::phase::enter("camera");
    let (p, h) = look(process, at)?;
    let framed = p.is_some_and(|p| inside(p, FRAMED));
    let (lo, hi) = screenmap::zoom_band(height);
    let zoomed = (lo..=hi).contains(&h) || spectator::zoom_holds(h, height);
    if framed && zoomed {
        return Ok("none");
    }
    if blocked(process).is_some() {
        return Ok("blocked");
    }
    let mut how = "zoom";
    if !framed {
        let near = p.is_some_and(|p| inside(p, ON_SCREEN));
        how = "arrows";
        if !near {
            if let Some(s) = state {
                // far: the game's Find view glides there (Ctrl+F, the state id, Return)
                super::ui::find_state(process, keys, s)?;
                // the zoom below reads only a settled camera (closed loop)
                how = "find";
            }
        }
        pan(process, keys, at, 24, Duration::from_millis(180))?;
    }
    if !zoomed || how == "find" {
        // closed loop: read back after every burst, stop in the band (screenmap::zoom_to)
        let zoomed = screenmap::zoom_to(process, keys, height);
        park(keys)?;
        zoomed?;
        // the zoom is about the screen centre: a short correction for a subject off-centre
        pan(process, keys, at, 6, Duration::from_millis(180))?;
    }
    park(keys)?;
    Ok(how)
}

fn park_point() -> (f64, f64) {
    std::env::var("HOI4_CURSOR_PARK")
        .ok()
        .and_then(|v| {
            let (x, y) = v.split_once(',')?;
            Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
        })
        .unwrap_or(PARK)
}

/// Move the cursor (no click, no wheel) to the park point (also after every action while the
/// camera is on: c287a's tooltips came from a cursor left where an order clicked).
pub(super) fn park(keys: &dyn GameInput) -> Result<()> {
    keys.scroll(GAME, park_point(), 0)
}

fn subject_json(s: &Subject) -> Value {
    json!({"x": s.centre.0.round(), "z": s.centre.1.round(), "state": s.state,
           "height": s.height.round(), "weight": (s.weight * 10.0).round() / 10.0, "kind": s.kind})
}

/// One line per camera look for the run's measure (e287/camera287.py reads mcp.stderr).
type Look = (Option<(f64, f64)>, f64);
/// Whether a look shows the subject framed at unit zoom.
fn on_subject(l: &Look) -> bool {
    l.0.is_some_and(|p| inside(p, FRAMED)) && spectator::unit_zoom(l.1)
}

fn log(
    hour: Option<i64>,
    what: &str,
    subject: Option<&Subject>,
    look: Option<&Look>,
    before: Option<&Look>,
    ms: Option<u64>,
) {
    let unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let on = look.map(on_subject);
    let on_before = before.map(on_subject);
    eprintln!(
        "[camera] {}",
        json!({"unix_ms": unix_ms, "hour": hour, "what": what, "marker": MARKER,
               "subject": subject.map(subject_json),
               "px": look.and_then(|l| l.0).map(|p| [p.0.round(), p.1.round()]),
               "height": look.map(|l| l.1.round()), "on_subject": on,
               "on_before": on_before, "ms": ms})
    );
}

/// The subject now: the war's place from the battles and plans, else the peace place.
fn candidate(
    process: &dyn Process,
    dir: &std::path::Path,
) -> (Option<Subject>, Vec<spectator::Spot>) {
    let battles = super::battles::battles(process, &Map::new()).unwrap_or(Value::Null);
    let armies = super::armies::armies(process).unwrap_or(Value::Null);
    let prov = |p: i32| province_point(dir, p);
    let state = |s: i32| state_point(dir, s);
    let spots = spectator::war_spots(&battles, &armies, &prov, &state);
    if let Some(s) = spectator::subject(&spots) {
        return (Some(s), spots);
    }
    let drawn = spectator::drawn_spots(&armies, &state);
    let home = if drawn.is_empty() {
        capital(process, dir).and_then(|c| state_point(dir, c).map(|p| (p, c)))
    } else {
        None
    };
    (spectator::peace_subject(&drawn, home), spots)
}

/// The executor's step: return the view to the held subject, reselecting when the hold allows.
fn auto_step(process: &dyn Process, keys: &dyn GameInput, hour: Option<i64>) -> Result<Value> {
    if !auto_on() {
        return Ok(json!({"camera": "off"}));
    }
    let (touched, due, reselect) = {
        let c = cam();
        if c.hold_until.is_some_and(|t| Instant::now() < t) {
            return Ok(json!({"camera": "director_hold"}));
        }
        let due = c.touched || c.last_eval.is_none_or(|t| t.elapsed() >= EVAL_EVERY);
        let reselect = c
            .held
            .as_ref()
            .is_none_or(|(_, since)| since.elapsed().as_secs_f64() >= spectator::HOLD_MIN_S);
        (c.touched, due, reselect)
    };
    if !due {
        return Ok(json!({"camera": "calm"}));
    }
    let dir = game_dir(process)
        .ok_or_else(|| Error::new("map_data_unavailable", "Game folder unavailable"))?;
    if reselect {
        let (pick, spots) = candidate(process, &dir);
        let mut c = cam();
        let held = c
            .held
            .as_ref()
            .map(|(s, since)| (s.clone(), since.elapsed().as_secs_f64()));
        let now_w = held.as_ref().map_or(0.0, |(s, _)| {
            if !spots.is_empty() {
                spectator::weight_at(&spots, s.centre)
            } else if s.kind == "standing" && pick.as_ref().is_none_or(|p| p.kind == "standing") {
                // peace, nothing acted lately: the divisions' place stays
                s.weight
            } else {
                // peace: a newer order's place (or a war that ended) replaces it after the hold
                0.0
            }
        });
        if let Choice::Take(s) = spectator::decide(held.as_ref().map(|(s, f)| (s, *f)), now_w, pick)
        {
            c.held = Some((s, Instant::now()));
        }
    }
    let held = cam().held.as_ref().map(|(s, _)| s.clone());
    let Some(subject) = held else {
        cam().last_eval = Some(Instant::now());
        log(hour, "no_subject", None, None, None, None);
        return Ok(json!({"camera": "no_subject"}));
    };
    // the view as the spectator saw it before this step (the measure's 'before')
    let before = look(process, subject.centre).ok();
    let started = Instant::now();
    let how = frame(process, keys, subject.centre, subject.state, subject.height)?;
    let moved = !matches!(how, "none" | "blocked");
    if moved || touched {
        park(keys)?;
    }
    let seen = look(process, subject.centre).ok();
    {
        let mut c = cam();
        c.last_eval = Some(Instant::now());
        c.touched = false;
        if moved {
            c.moves += 1;
        }
    }
    let ms = started.elapsed().as_millis() as u64;
    log(
        hour,
        how,
        Some(&subject),
        seen.as_ref(),
        before.as_ref(),
        Some(ms),
    );
    Ok(json!({"camera": "auto", "moved": how, "subject": subject_json(&subject)}))
}

/// A director's place: {state} or {province}.
fn place(dir: &std::path::Path, v: &Value) -> Result<(Point, Option<i32>)> {
    let state = v.get("state").and_then(Value::as_i64).map(|s| s as i32);
    let province = v.get("province").and_then(Value::as_i64).map(|p| p as i32);
    province
        .and_then(|p| province_point(dir, p))
        .or_else(|| state.and_then(|s| state_point(dir, s)))
        .map(|at| (at, state))
        .ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "Give a place as {\"state\": id} or {\"province\": id} known to the map",
            )
        })
}

/// A pan ends when the target is this close to the frame centre (game pixels).
const PAN_DONE: f64 = 120.0;

/// Seconds to wait before the next pan tap so the taps still needed (the target `off_px` from
/// the centre, `step_px` per tap as measured) spread over the `left_s` seconds left; at most
/// 8 s between taps. Pure.
fn tap_gap(left_s: f64, off_px: f64, step_px: f64) -> f64 {
    let taps = (off_px / step_px.max(1.0)).ceil().max(1.0);
    (left_s.max(0.0) / taps).clamp(0.0, 8.0)
}

/// One arrow tap (or a pair) towards bringing `p` within `slack` pixels of the frame centre.
fn tap_to_centre(keys: &dyn GameInput, p: Option<(f64, f64)>, slack: f64) -> Result<()> {
    let Some((x, y)) = p else {
        return keys.press_code(vk::DOWN);
    };
    let (cx, cy) = ((FRAMED.0 + FRAMED.2) / 2.0, (FRAMED.1 + FRAMED.3) / 2.0);
    if (x - cx).abs() > slack {
        keys.press_code(if x < cx { vk::LEFT } else { vk::RIGHT })?;
    }
    if (y - cy).abs() > slack {
        keys.press_code(if y < cy { vk::UP } else { vk::DOWN })?;
    }
    Ok(())
}

/// A slow pan from where the camera stands to `to` over `seconds`: arrow taps (each a short
/// glide of the game's camera) spaced evenly over the time asked, from the measured step.
/// c287a: the taps came 0-1.5 s apart and a 20 s pan ended in 1.8 s.
fn slow_pan(process: &dyn Process, keys: &dyn GameInput, to: Point, seconds: f64) -> Result<bool> {
    let start = Instant::now();
    let centre = ((FRAMED.0 + FRAMED.2) / 2.0, (FRAMED.1 + FRAMED.3) / 2.0);
    let off = |p: Option<(f64, f64)>| {
        p.map_or(2000.0, |p| {
            ((p.0 - centre.0).powi(2) + (p.1 - centre.1).powi(2)).sqrt()
        })
    };
    // a first guess of a tap's travel until one is measured (railway pans, 1.19.4)
    let mut step_px = 250.0;
    for _ in 0..200 {
        let before = off(look(process, to)?.0);
        if before <= PAN_DONE {
            return Ok(true);
        }
        if start.elapsed().as_secs_f64() > seconds * 1.5 + 5.0 {
            break;
        }
        // spread the taps still needed over the time left, the first one at once
        if start.elapsed().as_secs_f64() > 0.5 {
            let left = seconds - start.elapsed().as_secs_f64();
            crate::phase::sleep(Duration::from_secs_f64(tap_gap(left, before, step_px)));
        }
        tap_to_centre(keys, look(process, to)?.0, PAN_DONE * 0.7)?;
        screenmap::wait_camera_still(process, 900);
        let after = off(look(process, to)?.0);
        if before - after > 5.0 {
            step_px = before - after;
        }
    }
    Ok(false)
}

pub(super) fn tool() -> Value {
    json!({"name": TOOL, "description": "The spectator camera (for the film director and the executor; a player need not call it). auto:true: one camera step: the view returns to the subject at unit-visible zoom (at war the place with the most fighting and the main push, framed with its front and arrows; in peace where the last order acted, else where the divisions stand), held at least 40 s, moving only for a clearly busier place; the cursor is parked where it raises no tooltip. The executor calls it at the end of every tick. Director: goto {state|province, height?, hold_s?} frames that place (height = camera eye height, about 330 is unit zoom, 290-420 the band; default 330) and keeps the automatic camera off it for hold_s (default 20); pan {from, to, seconds, height?, hold_s?} frames `from` then pans slowly to `to` over about `seconds`; enabled:false turns the automatic camera off (true on again; HOI4_SPECTATOR_CAMERA=off at start); park:true only parks the cursor. Ordinary input only: arrow keys, the Find view, one wheel swoop at the screen centre; never pauses.", "inputSchema": {"type": "object", "properties": {
        "auto": {"type": "boolean"},
        "film": {"type": "boolean"},
        "hour": {"type": "integer"},
        "enabled": {"type": "boolean"},
        "park": {"type": "boolean"},
        "goto": {"type": "object", "properties": {"state": {"type": "integer", "minimum": 1, "maximum": 4095}, "province": {"type": "integer", "minimum": 1, "maximum": 99999}, "height": {"type": "number", "minimum": 100, "maximum": 3000}, "hold_s": {"type": "number", "minimum": 0, "maximum": 3600}}, "additionalProperties": false},
        "pan": {"type": "object", "properties": {"from": {"type": "object"}, "to": {"type": "object"}, "seconds": {"type": "number", "minimum": 1, "maximum": 120}, "height": {"type": "number", "minimum": 100, "maximum": 3000}, "hold_s": {"type": "number", "minimum": 0, "maximum": 3600}}, "required": ["from", "to", "seconds"], "additionalProperties": false},
        "lease_token": {"type": "string"}}, "required": ["lease_token"], "additionalProperties": false}})
}

pub(super) fn run(process: &dyn Process, keys: &dyn GameInput, args: &Value) -> Result<Value> {
    let hold = |v: &Value, default: f64| {
        let s = v.get("hold_s").and_then(Value::as_f64).unwrap_or(default);
        cam().hold_until = Some(Instant::now() + Duration::from_secs_f64(s.max(0.0)));
    };
    if let Some(on) = args.get("enabled").and_then(Value::as_bool) {
        let mut c = cam();
        c.enabled = Some(on);
        if on {
            c.hold_until = None;
        }
    }
    if let Some(g) = args.get("goto").filter(|v| v.is_object()) {
        let dir = game_dir(process)
            .ok_or_else(|| Error::new("map_data_unavailable", "Game folder unavailable"))?;
        let (at, state) = place(&dir, g)?;
        let height = g
            .get("height")
            .and_then(Value::as_f64)
            .unwrap_or(spectator::UNIT);
        keys.preflight()?;
        let how = frame(process, keys, at, state, height)?;
        park(keys)?;
        hold(g, 20.0);
        log(
            None,
            "director_goto",
            None,
            look(process, at).ok().as_ref(),
            None,
            None,
        );
        return Ok(json!({"camera": "goto", "moved": how, "x": at.0.round(), "z": at.1.round()}));
    }
    if let Some(p) = args.get("pan").filter(|v| v.is_object()) {
        let dir = game_dir(process)
            .ok_or_else(|| Error::new("map_data_unavailable", "Game folder unavailable"))?;
        let (from, state) = place(&dir, &p["from"])?;
        let (to, _) = place(&dir, &p["to"])?;
        let seconds = p.get("seconds").and_then(Value::as_f64).unwrap_or(10.0);
        let height = p
            .get("height")
            .and_then(Value::as_f64)
            .unwrap_or(spectator::UNIT);
        keys.preflight()?;
        // the automatic camera keeps off during the pan and the hold after it
        cam().hold_until = Some(Instant::now() + Duration::from_secs_f64(seconds * 2.0 + 30.0));
        if frame(process, keys, from, state, height)? == "blocked" {
            return Err(Error::new(
                "view_blocked",
                format!(
                    "A window stands over the map ({}): close it before the pan",
                    blocked(process).unwrap_or_default()
                ),
            ));
        }
        park(keys)?;
        let started = Instant::now();
        let reached = slow_pan(process, keys, to, seconds)?;
        park(keys)?;
        hold(p, 10.0);
        log(
            None,
            "director_pan",
            None,
            look(process, to).ok().as_ref(),
            None,
            None,
        );
        return Ok(json!({"camera": "pan", "reached": reached,
                         "seconds": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0}));
    }
    if args.get("auto") == Some(&Value::Bool(true)) {
        let hour = args.get("hour").and_then(Value::as_i64);
        // the executor says whether it films (its plan or environment); a director's auto call
        // without the key films
        let film = args.get("film").and_then(Value::as_bool).unwrap_or(true);
        cam().film = Some(film);
        if !film {
            return settle(process, keys, hour);
        }
        return auto_step(process, keys, hour);
    }
    if args.get("park") == Some(&Value::Bool(true)) {
        park(keys)?;
    }
    let c = cam();
    Ok(
        json!({"camera": if auto_on_locked(&c) { "on" } else { "off" },
              "held": c.held.as_ref().map(|(s, since)| json!({"subject": subject_json(s), "for_s": since.elapsed().as_secs()})),
              "director_hold_s": c.hold_until.map(|t| t.saturating_duration_since(Instant::now()).as_secs()),
              "moves": c.moves}),
    )
}

fn auto_on_locked(c: &Cam) -> bool {
    c.enabled.unwrap_or_else(|| {
        std::env::var("HOI4_SPECTATOR_CAMERA").map_or(true, |v| v != "off" && v != "0")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pan_spreads_its_taps_over_the_time_asked() {
        // c287a: a 20 s pan of about three taps' travel ended in 1.8 s
        assert!((tap_gap(20.0, 600.0, 200.0) - 20.0 / 3.0).abs() < 1e-9);
        // simulate: taps of 200 px over 600 px in 20 s land about evenly to the end
        let (mut t, mut off) = (0.0, 600.0);
        let mut first = true;
        while off > PAN_DONE {
            if !first {
                t += tap_gap(20.0 - t, off, 200.0);
            }
            first = false;
            t += 0.3; // the tap's own glide
            off -= 200.0;
        }
        assert!(t > 12.0 && t < 21.0, "pan took {t} s");
        // no time left: no waiting; never more than 8 s between taps
        assert_eq!(tap_gap(0.0, 600.0, 200.0), 0.0);
        assert_eq!(tap_gap(100.0, 100.0, 200.0), 8.0);
    }

    #[test]
    fn on_subject_needs_unit_zoom_not_the_c287a_strategic_heights() {
        let centre = Some((960.0, 540.0));
        assert!(on_subject(&(centre, 327.0)));
        assert!(!on_subject(&(centre, 641.0)));
        assert!(!on_subject(&(centre, 1015.0)));
        assert!(!on_subject(&(Some((100.0, 540.0)), 330.0)));
    }

    #[test]
    fn the_executors_camera_step_sends_only_what_the_tool_takes() {
        // the stream: hoi4_camera refused the executor's step 280 times
        // ("Unexpected input argument film"), so the camera never moved
        let schema = tool();
        let props = schema["inputSchema"]["properties"].as_object().unwrap();
        for film in [true, false] {
            let plan = serde_json::json!({"camera": film});
            let args = crate::plan_run::spectator_args(&plan, 1, "lease");
            for key in args.as_object().unwrap().keys() {
                assert!(props.contains_key(key), "hoi4_camera does not take {key}");
            }
            assert_eq!(args["film"], serde_json::json!(film));
        }
    }

    #[test]
    fn the_camera_owns_the_view_only_while_the_executor_films() {
        // on but never stepped: the input layer owns the view
        assert!(!view_owner_is_camera(true, None));
        assert!(!view_owner_is_camera(true, Some(false)));
        assert!(!view_owner_is_camera(false, Some(true)));
        assert!(view_owner_is_camera(true, Some(true)));
    }

    #[test]
    fn panel_tools_keep_the_view_and_map_tools_do_not() {
        assert!(panel_only("hoi4_production_set"));
        assert!(panel_only("hoi4_research_start"));
        assert!(panel_only("hoi4_event_choose"));
        assert!(panel_only(TOOL));
        for map in [
            "hoi4_construction_add",
            "hoi4_air_mission",
            "hoi4_diplomacy_act",
            "hoi4_railway_build",
        ] {
            assert!(!panel_only(map), "{map}");
        }
    }

    #[test]
    fn the_framed_box_is_inside_the_screen_and_the_park_point_outside_it() {
        assert!(inside(
            ((FRAMED.0 + FRAMED.2) / 2.0, (FRAMED.1 + FRAMED.3) / 2.0),
            FRAMED
        ));
        assert!(!inside(PARK, FRAMED));
        assert!(inside(PARK, (0.0, 0.0, 1920.0, 1080.0)));
    }
}
