//! the spectator camera's choices, pure (no input, no game): WHAT the view should
//! show and WHEN it may move. The input side (launch/macos/camera.rs) frames the chosen subject
//! with ordinary player input; the executor asks for one camera step at the end of every tick.
//!
//! Subject: at war the place with the most fighting (our battles, weighted by the divisions in
//! them) with the current main push (executing offensives, then executing fronts) as a smaller
//! weight, so a war with no battle yet shows its front; the subject is the weighted centre of
//! everything within one frame of the heaviest place, and its span sets the zoom so the front
//! line and the plan arrows stay in view. In peace (287C, after cut9): the drawn fronts and
//! arrows of the coming war when there are any, else the home: the capital's region at unit
//! zoom. 'Where orders act' is gone: in pr9b it was 70 of 89 looks and sent the view to Lazio,
//! the Sahara and back. General for any country and mod: only battles, plan orders, the
//! capital and map positions are used.
//!
//! Hold: a subject is kept for at least `HOLD_MIN_S`; afterwards it changes only when the new
//! one lies clearly elsewhere (more than `SAME_PLACE` map units away) and is clearly busier
//! (`BUSIER` times the fighting now at the held place), or nothing happens at the held place.
use serde_json::Value;

/// Map units (map/unitstacks.txt pixels, about 15 per degree of longitude) around a place that
/// one unit-zoom frame shows: the game's view is about 0.94 x 0.52 of the camera height across
/// (the strategic view at 750 spans Lisbon to Damascus, ~700 units, t5a film 24 s), so the
/// farthest unit zoom (UNIT_HIGH) shows about 110 units above and below its centre.
pub const FRAME_RADIUS: f64 = 100.0;
/// Two subjects closer than this are the same place (no move): a third of a frame.
pub const SAME_PLACE: f64 = 35.0;
/// Seconds a subject is held before another may replace it.
pub const HOLD_MIN_S: f64 = 40.0;
/// How much busier a new place must be to replace the held one.
pub const BUSIER: f64 = 1.5;
/// Camera heights (eye above the map; the game starts at 800, 50 is fully in, 3000 fully out)
/// of the unit-visible zoom. Live c287a (1920x1080): 327 showed the Belgian front at
/// unit level with clear division counters; 511-653 showed all of western and central Europe
/// (counters as pins). UNIT is the aim; a front wider than one frame there may take the camera
/// up to HIGH, never farther; never closer than LOW.
pub const UNIT: f64 = 330.0;
pub const UNIT_LOW: f64 = 290.0;
pub const UNIT_HIGH: f64 = 420.0;
/// A settled camera within this share of its aim counts as at the aim (one wheel event is 10%).
pub const ZOOM_TOLERANCE: f64 = 0.12;
/// The peace view: the country and its neighbours with counters as pins (live c287a: 511-653
/// showed western and central Europe; the middle of that band), one fixed height for all of peace.
pub const PEACE_OVERVIEW: f64 = 582.0;
/// The most a growing fight stretches the hold: a subject whose fighting grew to this multiple of
/// what it was when taken is held this many times `HOLD_MIN_S`.
pub const DWELL_GROWTH_MAX: f64 = 3.0;

/// How long a held subject is held before another may replace it: `HOLD_MIN_S`, longer in
/// proportion while the fighting at its place grows (a new battle, more divisions engaged, a
/// pocket being fought out), at most `DWELL_GROWTH_MAX` times. Pure.
pub fn dwell_s(taken_weight: f64, weight_now: f64) -> f64 {
    if taken_weight <= 0.0 || !weight_now.is_finite() {
        return HOLD_MIN_S;
    }
    HOLD_MIN_S * (weight_now / taken_weight).clamp(1.0, DWELL_GROWTH_MAX)
}

/// NO ZOOM OSCILLATION: whether a settled camera at `current` already serves an aim of `target`.
/// Inside the aim's band it does; for a unit-zoom aim, a camera farther out than the aim but still
/// inside the unit band shows the whole subject, so it stays (a reselection whose span changed
/// the aim from 330 to 400 and back zoomed every time before). Pure.
pub fn zoom_holds(current: f64, target: f64) -> bool {
    let (lo, hi) = (
        target * (1.0 - ZOOM_TOLERANCE),
        target * (1.0 + ZOOM_TOLERANCE),
    );
    if (lo..=hi).contains(&current) {
        return true;
    }
    target <= UNIT_HIGH && current >= lo && current <= UNIT_HIGH * (1.0 + ZOOM_TOLERANCE)
}

/// Whether a camera height is unit zoom on screen (the measure and the camera's own check). Pure.
pub fn unit_zoom(height: f64) -> bool {
    (UNIT_LOW * (1.0 - ZOOM_TOLERANCE)..=UNIT_HIGH * (1.0 + ZOOM_TOLERANCE)).contains(&height)
}

/// Whether a subject kind is the war's (a battle, a running push or front).
pub fn war_kind(kind: &str) -> bool {
    matches!(kind, "battle" | "push" | "front")
}
/// The ground half-height a frame shows is about 0.26 x the camera height; a subject of radius r
/// with a 15% margin needs height 4.5 r.
const HEIGHT_PER_SPAN: f64 = 4.5;

/// A map point (x, z) of the game's map coordinates (map/unitstacks.txt).
pub type Point = (f64, f64);

/// One weighted place: a battle, an executing push, an acted state.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    pub at: Point,
    pub weight: f64,
    pub state: Option<i32>,
    pub why: &'static str,
}

/// The chosen subject: its centre, a state inside it (for the game's Find view), the height
/// that frames it, its weight and what it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Subject {
    pub centre: Point,
    pub state: Option<i32>,
    pub height: f64,
    pub weight: f64,
    pub kind: &'static str,
}

fn dist(a: Point, b: Point) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

fn ints(v: &Value) -> Vec<i32> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_i64().map(|n| n as i32))
        .collect()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

/// Places of the fighting and the push from a battles read (hoi4_battles: `list` of battles
/// with province, state, engaged and reserve divisions on both sides) and an armies read
/// (hoi4_armies: armies and army groups with `plan`, or a state snapshot's `orders`). Battles
/// weigh the divisions engaged on both sides plus a quarter of the reserves; an executing
/// offensive weighs 0.3 per division spread over its target and path states; an executing front
/// 0.1 per division over its states. Pure.
pub fn war_spots(
    battles: &Value,
    armies: &Value,
    province_at: &dyn Fn(i32) -> Option<Point>,
    state_at: &dyn Fn(i32) -> Option<Point>,
) -> Vec<Spot> {
    let mut spots = Vec::new();
    for b in battles["list"].as_array().into_iter().flatten() {
        let at = b["province"]
            .as_i64()
            .and_then(|p| province_at(p as i32))
            .or_else(|| b["state"].as_i64().and_then(|s| state_at(s as i32)));
        let Some(at) = at else { continue };
        let engaged = num(&b["our_engaged"]) + num(&b["their_engaged"]);
        let reserve = num(&b["our_reserve"]) + num(&b["their_reserve"]);
        spots.push(Spot {
            at,
            weight: (engaged + 0.25 * reserve).max(1.0),
            state: b["state"].as_i64().map(|s| s as i32),
            why: "battle",
        });
    }
    let formations = armies["armies"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(armies["army_groups"].as_array().into_iter().flatten())
        .chain(armies["groups"].as_array().into_iter().flatten());
    let mut spread = |states: Vec<i32>, weight: f64, why: &'static str| {
        let at: Vec<(i32, Point)> = states
            .into_iter()
            .filter_map(|s| state_at(s).map(|p| (s, p)))
            .collect();
        let n = at.len() as f64;
        for (s, p) in at {
            spots.push(Spot {
                at: p,
                weight: weight / n,
                state: Some(s),
                why,
            });
        }
    };
    for army in formations {
        let orders = if army["plan"].is_array() {
            &army["plan"]
        } else {
            &army["orders"]
        };
        for order in orders.as_array().into_iter().flatten() {
            let divisions = num(&order["divisions"]);
            let mut pushed = false;
            for off in order["offensives"].as_array().into_iter().flatten() {
                if off["executing"] != Value::Bool(true) {
                    continue;
                }
                let mut states = ints(&off["target"]["states"]);
                states.extend(ints(&off["target_states"]));
                states.extend(ints(&off["path_states"]));
                states.sort_unstable();
                states.dedup();
                spread(states, 0.3 * num(&off["divisions"]).max(1.0), "push");
                pushed = true;
            }
            if !pushed && order["executing"] == Value::Bool(true) && order["kind"] == "front" {
                let mut states = ints(&order["line"]["states"]);
                states.extend(ints(&order["states"]));
                states.sort_unstable();
                states.dedup();
                spread(states, 0.1 * divisions.max(1.0), "front");
            }
        }
    }
    spots
}

/// Where most own divisions stand (an armies read's per-army `states` {state: divisions}, or
/// its `main_state`): the peace subject when the agent has not acted lately. Pure.
pub fn standing_spots(armies: &Value, state_at: &dyn Fn(i32) -> Option<Point>) -> Vec<Spot> {
    let mut by_state: std::collections::BTreeMap<i32, f64> = Default::default();
    for army in armies["armies"].as_array().into_iter().flatten() {
        if let Some(states) = army["states"].as_object() {
            for (s, n) in states {
                if let Ok(s) = s.parse::<i32>() {
                    *by_state.entry(s).or_default() += num(n);
                }
            }
        } else if let Some(s) = army["main_state"].as_i64() {
            *by_state.entry(s as i32).or_default() += num(&army["division_count"])
                .max(num(&army["divisions"]))
                .max(1.0);
        }
    }
    by_state
        .into_iter()
        .filter_map(|(s, n)| {
            state_at(s).map(|at| Spot {
                at,
                weight: 0.05 * n,
                state: Some(s),
                why: "standing",
            })
        })
        .collect()
}

/// The fighting (sum of weights) within one frame of `at`. Pure.
pub fn weight_at(spots: &[Spot], at: Point) -> f64 {
    spots
        .iter()
        .filter(|s| dist(s.at, at) <= FRAME_RADIUS)
        .map(|s| s.weight)
        .sum()
}

/// The subject of a set of spots: the spot with the most weight within one frame of it, the
/// weighted centre of everything in that frame, a height that frames it all (within the
/// unit-visible band) and the state of the heaviest spot near the centre. None without spots.
pub fn subject(spots: &[Spot]) -> Option<Subject> {
    let seed = spots.iter().max_by(|a, b| {
        weight_at(spots, a.at)
            .total_cmp(&weight_at(spots, b.at))
            .then(a.weight.total_cmp(&b.weight))
    })?;
    let near: Vec<&Spot> = spots
        .iter()
        .filter(|s| dist(s.at, seed.at) <= FRAME_RADIUS)
        .collect();
    let total: f64 = near.iter().map(|s| s.weight).sum();
    let centre = (
        near.iter().map(|s| s.at.0 * s.weight).sum::<f64>() / total,
        near.iter().map(|s| s.at.1 * s.weight).sum::<f64>() / total,
    );
    let span = near.iter().map(|s| dist(s.at, centre)).fold(0.0, f64::max);
    let state = near
        .iter()
        .filter(|s| s.state.is_some())
        .min_by(|a, b| dist(a.at, centre).total_cmp(&dist(b.at, centre)))
        .and_then(|s| s.state);
    let kind = if near.iter().any(|s| s.why == "battle") {
        "battle"
    } else {
        seed.why
    };
    Some(Subject {
        centre,
        state,
        height: (HEIGHT_PER_SPAN * span).clamp(UNIT, UNIT_HIGH),
        weight: total,
        kind,
    })
}

/// What the camera does with a candidate: keep the held subject or take the new one.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    Keep,
    Take(Subject),
}

/// The hold rule. `held`: the subject held now and for how many seconds; `held_weight_now`:
/// the fighting at its place now (from the same spots as `candidate`). Pure.
pub fn decide(
    held: Option<(&Subject, f64)>,
    held_weight_now: f64,
    candidate: Option<Subject>,
) -> Choice {
    let Some(new) = candidate else {
        return Choice::Keep;
    };
    let Some((old, for_s)) = held else {
        return Choice::Take(new);
    };
    // at war the fighting always wins over a peace place (where orders act, where divisions
    // stand), at once: c287a held an acting state inside Germany for 2-3 minutes of the May war
    if war_kind(new.kind) && !war_kind(old.kind) {
        return Choice::Take(new);
    }
    let dwell = dwell_s(old.weight, held_weight_now);
    if dist(old.centre, new.centre) <= SAME_PLACE {
        // the same place: follow its centre and framing only when they drifted clearly
        return if for_s >= dwell && dist(old.centre, new.centre) > SAME_PLACE / 2.0 {
            Choice::Take(new)
        } else {
            Choice::Keep
        };
    }
    if for_s < dwell {
        return Choice::Keep;
    }
    if held_weight_now <= 0.0 || new.weight >= BUSIER * held_weight_now {
        return Choice::Take(new);
    }
    Choice::Keep
}

/// The fronts and arrows drawn now, executing or not (peace: the coming war's front): a front
/// weighs 0.1 per division over its states, an arrow 0.3 per division over its target states.
/// Kind "border" (not a war kind: a war subject replaces it at once). Pure.
pub fn drawn_spots(armies: &Value, state_at: &dyn Fn(i32) -> Option<Point>) -> Vec<Spot> {
    let mut spots = Vec::new();
    let formations = armies["armies"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(armies["army_groups"].as_array().into_iter().flatten())
        .chain(armies["groups"].as_array().into_iter().flatten());
    let mut spread = |mut states: Vec<i32>, weight: f64| {
        states.sort_unstable();
        states.dedup();
        let at: Vec<(i32, Point)> = states
            .into_iter()
            .filter_map(|s| state_at(s).map(|p| (s, p)))
            .collect();
        let n = at.len() as f64;
        for (s, p) in at {
            spots.push(Spot {
                at: p,
                weight: weight / n,
                state: Some(s),
                why: "border",
            });
        }
    };
    for army in formations {
        let orders = if army["plan"].is_array() {
            &army["plan"]
        } else {
            &army["orders"]
        };
        for order in orders.as_array().into_iter().flatten() {
            if order["kind"] != "front" {
                continue;
            }
            let mut states = ints(&order["line"]["states"]);
            states.extend(ints(&order["states"]));
            spread(states, 0.1 * num(&order["divisions"]).max(1.0));
            for off in order["offensives"].as_array().into_iter().flatten() {
                let mut states = ints(&off["target"]["states"]);
                states.extend(ints(&off["target_states"]));
                spread(states, 0.3 * num(&off["divisions"]).max(1.0));
            }
        }
    }
    spots
}

/// The peace subject: the drawn fronts and arrows, else the home (the capital state's centre)
/// at unit zoom. Pure.
pub fn peace_subject(drawn: &[Spot], home: Option<(Point, i32)>) -> Option<Subject> {
    if let Some(s) = subject(drawn) {
        return Some(s);
    }
    home.map(|(at, state)| Subject {
        centre: at,
        state: Some(state),
        height: PEACE_OVERVIEW,
        weight: 0.0,
        kind: "home",
    })
}

#[cfg(test)]
mod tests;
