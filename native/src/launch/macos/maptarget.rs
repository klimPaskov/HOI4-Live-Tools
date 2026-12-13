//! Map targets of the generic route (seat G, 10 Dec 2026): a province, a state, a strategic region
//! (or sea zone) or a state's air base named by its id, turned into a screen point through the
//! game's own camera, so `hoi4_ui_act` can click, right-click, hover or drag on the map exactly as
//! a player does (a raid or a mission target, a mod's map interaction, a unit counter) with no
//! fixed screen coordinates.
//!
//! Where a target lies comes from the map files of the content the game loaded (install plus
//! enabled mods, `mapdata::game_dir`): province positions (map/unitstacks.txt), states
//! (history/states), strategic regions (map/strategicregions), air bases (map/buildings.txt). The
//! camera is brought there with the game's Find view (by the target's state) or, for a province in
//! no state (a sea zone), with the arrow keys; the point is projected with the live camera
//! (`screenmap::to_screen`) and refused when it is not in the open map or lies under a shown
//! widget of an open window. What the input then did is read back by the caller (the windows that
//! opened, the selection, a `verify` probe).
use super::{mapdata, screenmap, ui::read};
use crate::{
    error::{Error, Result},
    learn::uitree::Window,
    platform::{game_input::GameInput, Process},
};
use serde_json::{json, Value};
use std::{collections::HashMap, path::Path, time::Duration};

/// What a target names, as given to the tool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Target {
    Province(i32),
    State(i32),
    Region(i32),
    AirBase(i32),
}

/// A target with its map point and the state the Find view centres.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Resolved {
    pub target: Target,
    pub province: Option<i32>,
    pub state: Option<i32>,
    pub point: (f64, f64),
}

/// The open map: inside the game window, clear of its edges (top bar, outliner and the map
/// controls are windows and are checked against the widgets as well).
const MAP_AREA: (f64, f64, f64, f64) = (40.0, 70.0, 1880.0, 1040.0);

/// Parse `{"province": N}` / `{"state": N}` / `{"strategic_region": N}` (also `sea_zone`) /
/// `{"air_base": STATE}`, with `unit: true` to aim at the unit counter's height.
pub(super) fn parse(v: &Value) -> Result<(Target, bool)> {
    let o = v.as_object().ok_or_else(|| {
        Error::new(
            "invalid_arguments",
            "target: an object such as {\"province\": 6583} or {\"state\": 64}",
        )
    })?;
    let id = |k: &str| o.get(k).and_then(Value::as_i64).map(|n| n as i32);
    let named: Vec<Target> = [
        id("province").map(Target::Province),
        id("state").map(Target::State),
        id("strategic_region")
            .or_else(|| id("sea_zone"))
            .map(Target::Region),
        id("air_base").map(Target::AirBase),
    ]
    .into_iter()
    .flatten()
    .collect();
    let unit = match o.get("unit") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(Error::new(
                "invalid_arguments",
                "target.unit: true or false",
            ))
        }
    };
    if let Some(k) = o.keys().find(|k| {
        !matches!(
            k.as_str(),
            "province" | "state" | "strategic_region" | "sea_zone" | "air_base" | "unit"
        )
    }) {
        return Err(Error::new(
            "invalid_arguments",
            format!("target.{k}: a target names one of province, state, strategic_region (sea_zone), air_base (a state id), and optionally unit:true"),
        ));
    }
    match named.as_slice() {
        [t] if matches!(t, Target::Province(n) | Target::State(n) | Target::Region(n) | Target::AirBase(n) if *n > 0) => {
            Ok((*t, unit))
        }
        _ => Err(Error::new(
            "invalid_arguments",
            "target names exactly one positive id: province, state, strategic_region (sea_zone) or air_base",
        )),
    }
}

/// The map data a target is resolved with (pure inputs, so the choice is tested offline).
pub(super) struct MapFacts<'a> {
    pub positions: &'a HashMap<i32, (f64, f64)>,
    pub province_states: &'a HashMap<i32, i32>,
    pub regions: &'a HashMap<i32, i32>,
    pub air_bases: &'a HashMap<i32, (f64, f64)>,
}

fn nearest(points: impl Iterator<Item = (i32, (f64, f64))>, to: (f64, f64)) -> Option<i32> {
    points
        .map(|(p, (x, z))| (p, (x - to.0).powi(2) + (z - to.1).powi(2)))
        .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
        .map(|(p, _)| p)
}

fn mean(points: &[(f64, f64)]) -> Option<(f64, f64)> {
    (!points.is_empty()).then(|| {
        let n = points.len() as f64;
        (
            points.iter().map(|p| p.0).sum::<f64>() / n,
            points.iter().map(|p| p.1).sum::<f64>() / n,
        )
    })
}

/// Where a target is: a province at its own point; a state or a strategic region at its province
/// nearest the centre of its provinces (a point that surely lies inside it); an air base at the
/// base's own position.
pub(super) fn resolve(t: Target, m: &MapFacts<'_>) -> Result<Resolved> {
    let missing = |what: String| Error::new("invalid_target", what);
    match t {
        Target::Province(p) => {
            let point = *m.positions.get(&p).ok_or_else(|| {
                missing(format!(
                    "Province {p} has no map position in the loaded map files"
                ))
            })?;
            Ok(Resolved {
                target: t,
                province: Some(p),
                state: m.province_states.get(&p).copied(),
                point,
            })
        }
        Target::State(s) | Target::Region(s) => {
            let members: Vec<(i32, (f64, f64))> = if matches!(t, Target::State(_)) {
                m.province_states
                    .iter()
                    .filter(|(_, st)| **st == s)
                    .filter_map(|(p, _)| m.positions.get(p).map(|x| (*p, *x)))
                    .collect()
            } else {
                m.regions
                    .iter()
                    .filter(|(_, r)| **r == s)
                    .filter_map(|(p, _)| m.positions.get(p).map(|x| (*p, *x)))
                    .collect()
            };
            let pts: Vec<(f64, f64)> = members.iter().map(|x| x.1).collect();
            let centre = mean(&pts).ok_or_else(|| {
                missing(if matches!(t, Target::State(_)) {
                    format!("State {s} has no province with a map position")
                } else {
                    format!("Strategic region {s} has no province with a map position")
                })
            })?;
            let p = nearest(members.into_iter(), centre).unwrap_or_default();
            Ok(Resolved {
                target: t,
                province: Some(p),
                state: m.province_states.get(&p).copied(),
                point: m.positions[&p],
            })
        }
        Target::AirBase(s) => {
            let point = *m.air_bases.get(&s).ok_or_else(|| {
                missing(format!(
                    "State {s} has no air base position in map/buildings.txt"
                ))
            })?;
            Ok(Resolved {
                target: t,
                province: None,
                state: Some(s),
                point,
            })
        }
    }
}

/// Why a screen point cannot take a map input now: outside the open map, or under a shown widget
/// of an open window (the input would reach the window, not the map). Pure.
pub(super) fn blocked(point: (f64, f64), windows: &[Window]) -> Option<String> {
    let (x0, y0, x1, y1) = MAP_AREA;
    if !(x0..x1).contains(&point.0) || !(y0..y1).contains(&point.1) {
        return Some(format!(
            "the point ({:.0}, {:.0}) is outside the open map",
            point.0, point.1
        ));
    }
    windows.iter().filter(|w| w.visible).find_map(|w| {
        w.widgets
            .iter()
            .find(|x| {
                // only a widget's own sprite covers the map; a derived box (a row's children)
                // may span gaps the map shows through
                x.shown
                    && x.at_from.is_none()
                    && x.at.is_some_and(|[ax, ay, aw, ah]| {
                        aw > 0
                            && ah > 0
                            && (ax as f64..(ax + aw) as f64).contains(&point.0)
                            && (ay as f64..(ay + ah) as f64).contains(&point.1)
                    })
            })
            .map(|x| {
                format!(
                    "the point ({:.0}, {:.0}) lies under {} of the open window {}",
                    point.0, point.1, x.id, w.id
                )
            })
    })
}

fn facts_dir(process: &dyn Process) -> Result<std::path::PathBuf> {
    let exe = process
        .identity()
        .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
        .exe
        .clone();
    mapdata::game_dir(&exe)
}

/// Resolve a target from the loaded map files.
pub(super) fn locate(process: &dyn Process, t: Target) -> Result<(Resolved, std::path::PathBuf)> {
    let dir = facts_dir(process)?;
    let positions = mapdata::positions(&dir)?;
    let province_states = super::wars::province_states(&dir)?;
    let regions = if matches!(t, Target::Region(_)) {
        mapdata::province_regions(&dir)?
    } else {
        Default::default()
    };
    let air_bases = if matches!(t, Target::AirBase(_)) {
        mapdata::air_base_positions(&dir)?
    } else {
        Default::default()
    };
    let r = resolve(
        t,
        &MapFacts {
            positions: &positions,
            province_states: &province_states,
            regions: &regions,
            air_bases: &air_bases,
        },
    )?;
    Ok((r, dir))
}

fn inside(p: Option<(f64, f64)>) -> bool {
    let (x0, y0, x1, y1) = MAP_AREA;
    p.is_some_and(|(x, y)| {
        (x0 + 80.0..x1 - 80.0).contains(&x) && (y0 + 60.0..y1 - 60.0).contains(&y)
    })
}

/// Bring the target on screen with ordinary input and give its screen point: where it is already
/// well inside the map nothing moves; else the Find view centres its state; a target in no state
/// (a sea zone) is panned to with the arrow keys (at most 24 taps).
pub(super) fn aim(
    process: &dyn Process,
    keys: &dyn GameInput,
    r: &Resolved,
    dir: &Path,
    unit: bool,
) -> Result<(f64, f64)> {
    let height = if unit {
        r.province
            .and_then(|p| mapdata::unit_heights(dir).ok()?.get(&p).copied())
            .unwrap_or(screenmap::GROUND)
    } else {
        screenmap::GROUND
    };
    let (x, z) = r.point;
    let project = || {
        read(process, |rd, i| {
            screenmap::to_screen_at(rd, i, x, height, z)
        })
    };
    if let at @ Some(_) = project()? {
        if inside(at) {
            return Ok(at.unwrap());
        }
    }
    if let Some(s) = r.state {
        super::ui::find_state(process, keys, s)?;
        if let at @ Some(_) = project()? {
            if inside(at) {
                return Ok(at.unwrap());
            }
        }
    }
    use crate::platform::game_input::vk;
    for _ in 0..24 {
        let key = match project()? {
            at if inside(at) => return Ok(at.unwrap()),
            Some((px, py)) => {
                let (dx, dy) = ((px - 960.0) / 1840.0, (py - 555.0) / 970.0);
                if dx.abs() >= dy.abs() {
                    if dx < 0.0 {
                        vk::LEFT
                    } else {
                        vk::RIGHT
                    }
                } else if dy < 0.0 {
                    vk::UP
                } else {
                    vk::DOWN
                }
            }
            None => vk::DOWN,
        };
        keys.press_code(key)?;
        crate::phase::sleep(Duration::from_millis(200));
        screenmap::wait_camera_still(process, 900);
    }
    Err(Error::new(
        "target_not_on_screen",
        format!(
            "{:?} could not be brought into the open map (Find and 24 arrow taps)",
            r.target
        ),
    ))
}

// ---- a point inside the province, off its counter (live zgv, 10 Dec) -------------------------------
// The unitstacks position of a province is where its unit counter and the state's map icons stand:
// a click there selects the divisions or presses an icon (live: a click on state 64 at Berlin's
// position opened the technology view, not the state). A click meant for the province or state
// lands on a deep pixel of the province in map/provinces.bmp, away from that position.

/// Province id -> its colour in provinces.bmp (map/definition.csv `id;r;g;b;...`). Pure.
pub(super) fn province_colours(definition: &str) -> HashMap<i32, u32> {
    definition
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(';').collect();
            let n = |i: usize| f.get(i)?.trim().parse::<u32>().ok();
            Some((
                f.first()?.trim().parse::<i32>().ok()?,
                (n(1)? << 16) | (n(2)? << 8) | n(3)?,
            ))
        })
        .collect()
}

/// A deep pixel of the province coloured `rgb` in a 24-bit provinces.bmp (bottom-up rows: row =
/// map z), at about 12 map pixels (or 60% of the province's reach, when smaller) from `counter`,
/// as a map (x, z) point; None when the file or the province gives none. Pure.
pub(super) fn inner_point(bmp: &[u8], rgb: u32, counter: (f64, f64)) -> Option<(f64, f64)> {
    if bmp.len() < 54 || &bmp[..2] != b"BM" {
        return None;
    }
    let le32 = |o: usize| u32::from_le_bytes(bmp[o..o + 4].try_into().unwrap());
    let (offset, w, h) = (le32(10) as usize, le32(18) as i64, le32(22) as i32);
    if u16::from_le_bytes([bmp[28], bmp[29]]) != 24 || w <= 0 || h <= 0 {
        return None;
    }
    let (w, h) = (w as usize, h as usize);
    let stride = (w * 3).div_ceil(4) * 4;
    if offset + stride * h > bmp.len() {
        return None;
    }
    let at = |x: i64, y: i64| -> Option<u32> {
        if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
            return None;
        }
        let o = offset + y as usize * stride + x as usize * 3;
        Some(u32::from(bmp[o]) | (u32::from(bmp[o + 1]) << 8) | (u32::from(bmp[o + 2]) << 16))
    };
    // only the rows near the counter: a province is far smaller than 200 map pixels
    let (cx, cz) = counter;
    let y0 = (cz as i64 - 200).max(0);
    let y1 = (cz as i64 + 200).min(h as i64 - 1);
    let x0 = (cx as i64 - 200).max(0);
    let x1 = (cx as i64 + 200).min(w as i64 - 1);
    const DEPTH: i64 = 3;
    let mut deep = Vec::new();
    for y in y0..=y1 {
        for x in x0..=x1 {
            if at(x, y) != Some(rgb) {
                continue;
            }
            if [(DEPTH, 0), (-DEPTH, 0), (0, DEPTH), (0, -DEPTH)]
                .iter()
                .all(|(dx, dy)| at(x + dx, y + dy) == Some(rgb))
            {
                let p = (x as f64 + 0.5, y as f64 + 0.5);
                deep.push((p, ((p.0 - cx).powi(2) + (p.1 - cz).powi(2)).sqrt()));
            }
        }
    }
    let reach = deep.iter().map(|d| d.1).fold(0.0, f64::max);
    if reach <= 0.0 {
        return None;
    }
    let want = (reach * 0.6).min(12.0);
    deep.into_iter()
        .min_by(|a, b| (a.1 - want).abs().total_cmp(&(b.1 - want).abs()))
        .map(|d| d.0)
}

/// Move a province or state target's point off the unit counter onto the province itself (a
/// unit target and an air base keep theirs). Unchanged when the map files give no inner point.
pub(super) fn off_counter(dir: &Path, r: &mut Resolved) {
    if matches!(r.target, Target::AirBase(_)) {
        return;
    }
    let Some(p) = r.province else { return };
    let colours = crate::script::cached(dir, "maptarget_colours", |d| {
        province_colours(&std::fs::read_to_string(d.join("map/definition.csv")).unwrap_or_default())
    });
    let Some(rgb) = colours.get(&p).copied() else {
        return;
    };
    let bmp = crate::script::cached(dir, "maptarget_provinces_bmp", |d| {
        std::fs::read(d.join("map/provinces.bmp")).unwrap_or_default()
    });
    if let Some(q) = inner_point(&bmp, rgb, r.point) {
        r.point = q;
    }
}

/// What the answer says of a map target.
pub(super) fn describe(r: &Resolved, screen: (f64, f64), unit: bool) -> Value {
    json!({"target": format!("{:?}", r.target), "province": r.province, "state": r.state,
        "unit_height": unit, "screen": [screen.0.round(), screen.1.round()]})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::learn::uitree::Widget;

    type Facts = (
        HashMap<i32, (f64, f64)>,
        HashMap<i32, i32>,
        HashMap<i32, i32>,
        HashMap<i32, (f64, f64)>,
    );
    fn facts() -> Facts {
        // state 64: provinces 1 (west), 2 (centre), 3 (east); sea zone 9 in region 200 with 1
        let positions = HashMap::from([
            (1, (0.0, 0.0)),
            (2, (10.0, 0.0)),
            (3, (20.0, 0.0)),
            (9, (5.0, 50.0)),
        ]);
        let states = HashMap::from([(1, 64), (2, 64), (3, 64)]);
        let regions = HashMap::from([(9, 200), (1, 200)]);
        let bases = HashMap::from([(64, (11.0, 1.0))]);
        (positions, states, regions, bases)
    }

    #[test]
    fn targets_parse_by_one_id_and_resolve_from_the_map_files() {
        assert_eq!(
            parse(&json!({"province": 6583})).unwrap(),
            (Target::Province(6583), false)
        );
        assert_eq!(
            parse(&json!({"state": 64, "unit": true})).unwrap(),
            (Target::State(64), true)
        );
        assert_eq!(
            parse(&json!({"sea_zone": 200})).unwrap().0,
            Target::Region(200)
        );
        assert!(
            parse(&json!({"province": 1, "state": 2})).is_err(),
            "one id only"
        );
        assert!(
            parse(&json!({"x": 100, "y": 200})).is_err(),
            "no screen coordinates"
        );
        assert!(parse(&json!({"state": 0})).is_err());
        let (p, s, r, b) = facts();
        let m = MapFacts {
            positions: &p,
            province_states: &s,
            regions: &r,
            air_bases: &b,
        };
        let st = resolve(Target::State(64), &m).unwrap();
        assert_eq!(
            (st.province, st.state, st.point),
            (Some(2), Some(64), (10.0, 0.0)),
            "the province nearest the state's centre"
        );
        let sea = resolve(Target::Province(9), &m).unwrap();
        assert_eq!(
            sea.state, None,
            "a sea zone has no state: panned to, not found"
        );
        let reg = resolve(Target::Region(200), &m).unwrap();
        assert!(matches!(reg.province, Some(1) | Some(9)));
        let base = resolve(Target::AirBase(64), &m).unwrap();
        assert_eq!(base.point, (11.0, 1.0));
        assert_eq!(
            resolve(Target::Province(77), &m).unwrap_err().code,
            "invalid_target"
        );
        assert_eq!(
            resolve(Target::AirBase(65), &m).unwrap_err().code,
            "invalid_target"
        );
    }

    #[test]
    fn a_point_under_an_open_window_or_off_the_map_takes_no_map_input() {
        let w = Window {
            id: "production_window".into(),
            source: "view".into(),
            visible: true,
            widgets: vec![Widget {
                id: "production_window/bg".into(),
                name: "bg".into(),
                kind: Some("icon".into()),
                at: Some([0, 60, 700, 900]),
                shown: true,
                state: None,
                text: None,
                script: None,
                at_from: None,
            }],
        };
        assert!(blocked((300.0, 400.0), std::slice::from_ref(&w))
            .unwrap()
            .contains("production_window/bg"));
        assert!(blocked((1000.0, 400.0), std::slice::from_ref(&w)).is_none());
        assert!(blocked((1000.0, 1070.0), std::slice::from_ref(&w))
            .unwrap()
            .contains("outside"));
        let mut closed = w;
        closed.visible = false;
        assert!(blocked((300.0, 400.0), &[closed]).is_none());
    }

    #[test]
    fn a_province_click_lands_inside_the_province_off_its_counter() {
        // 40 x 20 map, province A (red) on the left 30 columns, B (blue) on the right
        let (w, h) = (40usize, 20usize);
        let stride = (w * 3).div_ceil(4) * 4;
        let mut v = b"BM".to_vec();
        v.resize(54, 0);
        v[10..14].copy_from_slice(&54u32.to_le_bytes());
        v[18..22].copy_from_slice(&(w as u32).to_le_bytes());
        v[22..26].copy_from_slice(&(h as u32).to_le_bytes());
        v[28..30].copy_from_slice(&24u16.to_le_bytes());
        for _y in 0..h {
            let mut row = vec![0u8; stride];
            for x in 0..w {
                let c: u32 = if x < 30 { 0xff0000 } else { 0x0000ff };
                row[x * 3] = (c & 0xff) as u8;
                row[x * 3 + 1] = ((c >> 8) & 0xff) as u8;
                row[x * 3 + 2] = (c >> 16) as u8;
            }
            v.extend(row);
        }
        assert_eq!(
            province_colours("1;255;0;0;land\n2;0;0;255;land")[&1],
            0xff0000
        );
        let counter = (15.0, 10.0);
        let p = inner_point(&v, 0xff0000, counter).unwrap();
        let d = ((p.0 - counter.0).powi(2) + (p.1 - counter.1).powi(2)).sqrt();
        assert!((6.0..=13.0).contains(&d), "off the counter: {p:?} at {d}");
        assert!(
            p.0 < 27.0 && p.0 > 3.0 && p.1 > 3.0 && p.1 < 17.0,
            "deep inside A: {p:?}"
        );
        assert_eq!(inner_point(&v, 0x00ff00, counter), None, "no such province");
    }
}
