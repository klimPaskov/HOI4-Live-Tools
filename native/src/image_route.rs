//! The fast read route and the two calls of the c10 contract (W/c10/perf/CONTRACT.md):
//! `hoi4_snapshot` (every section a tick needs from one image of one game hour, with per-section
//! change counters) and `hoi4_orders` (a list of orders in one call, no UI, a result per order).
//!
//! Every read tool listed in [`IMAGE_READS`] runs against the current image (crate::image) instead of
//! the live process, and the same tool with the same arguments in the same image generation is answered
//! from the memo. Any other tool call invalidates the image (an order's verification always reads fresh).
//! Kill switch: `HOI4_IMAGE=0` (every read goes live as before).
use crate::{
    error::{Error, Result},
    image::{self, ImageProcess, SectionKept},
    platform::Process,
};
use serde_json::{json, Map, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

/// The read tools that run on the image. Pure memory reads (no window, no input); a tool that also
/// asks the module's channel keeps doing so (without waiting behind an order: inproc_session.rs).
pub const IMAGE_READS: &[&str] = &[
    "hoi4_armies",
    "hoi4_wars",
    "hoi4_states",
    "hoi4_supply",
    "hoi4_fleets",
    "hoi4_commanders",
    "hoi4_events",
    "hoi4_alerts",
    "hoi4_stockpile",
    "hoi4_special_projects",
    "hoi4_occupation",
    "hoi4_mios",
    "hoi4_battles",
    "hoi4_war_stats",
    "hoi4_diplomacy_state",
    "hoi4_air",
    "hoi4_air_regions",
    "hoi4_country_status",
    "hoi4_economy",
    "hoi4_economy_detail",
    "hoi4_resources",
    "hoi4_reach",
    "hoi4_province_graph",
    "hoi4_province_controllers",
    "hoi4_designs",
    "hoi4_template_get",
    "hoi4_division_templates",
    "hoi4_pockets",
    "hoi4_officer_corps_state",
    "hoi4_decisions_state",
    "hoi4_encirclement_candidates",
    "hoi4_intelligence",
    "hoi4_convoys",
    "hoi4_production_lines",
    "hoi4_production_shortages",
    "hoi4_naval_production_options",
    "hoi4_construction_queue",
    "hoi4_research_extras",
    "hoi4_doctrines",
    "hoi4_focus_completed",
    "hoi4_invasion_gates",
    "hoi4_navair_settings",
];

/// Tools that neither change the game nor need a fresh image after them (the rest invalidate it).
const HARMLESS: &[&str] = &[
    "hoi4_overview",
    "hoi4_session",
    "hoi4_capabilities",
    "hoi4_observe",
    "hoi4_wait_change",
    "hoi4_wait_for",
    "hoi4_snapshot",
    "hoi4_state_snapshot",
    "hoi4_input_lease",
    "hoi4_camera",
    "hoi4_map_mode",
];

pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("HOI4_IMAGE").map_or(true, |v| v != "0"))
}

pub fn is_image_read(name: &str) -> bool {
    IMAGE_READS.contains(&name)
}

/// Called for every adapter tool call that does not run on the image.
pub fn note_call(name: &str) {
    // a later look at a posted order (hoi4_orders' verdicts) reads only: it neither drops the image nor counts as a
    // write (every war hour with an order waiting broke the armies keep and the hour's shared reads)
    let look = matches!(
        image::verdict_mode(),
        image::VerdictMode::Early | image::VerdictMode::Judge | image::VerdictMode::Final
    );
    if !HARMLESS.contains(&name) && !is_image_read(name) && !look {
        image::store().invalidate();
        image::note_write_scoped(!image::army_neutral_tool(name));
    }
}

/// Reads one picture and the tool calls of the same game hour share (same tool, same arguments), while nothing was
/// written in between: the armies read and the reads the divisions section is made of. A war bed (1.20.2) read the
/// armies twice and the supply/battles under the divisions again for every tool call of the hour, on the game's
/// main thread each time.
const SHARED_READS: &[&str] = &[
    "hoi4_armies",
    "hoi4_supply",
    "hoi4_battles",
    "hoi4_province_controllers",
];

/// key -> (game hour, write epoch, body). Bounded: one game hour's reads.
/// The game session's type as the in-process module last read it on the main thread (the server class of the
/// session it posts to): single_player, host or client; "" before a read or without the module (answered unknown).
/// The runtime owns the game's clock only in single player: in a multiplayer session the host's clock runs.
static SESSION: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Keep the session type a module answer states (`"session"`: a type string, or {type, server}).
pub fn note_session(answer: &Value) {
    let kind = answer["session"]["type"]
        .as_str()
        .or_else(|| answer["session"].as_str());
    if let Some(kind) =
        kind.filter(|k| matches!(*k, "single_player" | "host" | "client" | "unknown"))
    {
        let mut s = SESSION.lock().unwrap_or_else(|p| p.into_inner());
        if *s != kind {
            eprintln!(
                "[session] {}",
                json!({"type": kind, "was": if s.is_empty() { "unknown" } else { s.as_str() }})
            );
            *s = kind.to_string();
        }
    }
}

/// The session type for the picture's header (unknown before the module read it).
pub fn session() -> String {
    let s = SESSION.lock().unwrap_or_else(|p| p.into_inner());
    if s.is_empty() {
        "unknown".into()
    } else {
        s.clone()
    }
}

type SharedEntry = (i32, u64, Arc<Value>);

/// Reads shared by the sections of one picture hour; the bodies are copied outside the lock (a large view copied
/// under it held every other section thread).
static SHARED: std::sync::Mutex<BTreeMap<String, SharedEntry>> =
    std::sync::Mutex::new(BTreeMap::new());

fn shared_get(k: &str, hour: i32, epoch: u64) -> Option<Value> {
    let hit = {
        let g = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        g.get(k)
            .filter(|(h, e, _)| *h == hour && *e == epoch)
            .map(|x| x.2.clone())
    };
    hit.map(|v| (*v).clone())
}

fn shared_put(k: String, hour: i32, epoch: u64, v: &Value) {
    let v = Arc::new(v.clone());
    let mut g = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|_, (h, e, _)| *h == hour && *e == epoch);
    if g.len() < 64 {
        g.insert(k, (hour, epoch, v));
    }
}

fn stamp(p: &dyn Process) -> Result<i32> {
    crate::game::date_raw(p)
}

thread_local! {
    /// The image a hoi4_snapshot runs its sections on, with the current section's trace.
    static SNAP: RefCell<Option<Arc<image::Image>>> = const { RefCell::new(None) };
    static TRACE: RefCell<Option<image::Trace>> = const { RefCell::new(None) };
    /// Shared reads a picture's section took from a tool call of the same hour (the timing row says "shared").
    static SHARED_HITS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

fn key(name: &str, args: &Value) -> String {
    format!(
        "{name}\u{1}{}",
        serde_json::to_string(args).unwrap_or_default()
    )
}

/// Run a read tool on the image. `call` is the adapter's own call with the process it is given.
/// A failure on the image drops the image and the tool runs once live (today's path), so a reader
/// that does not suit the image costs one extra try, never a wrong answer.
pub fn read(
    live: &dyn Process,
    name: &str,
    args: &Value,
    call: &dyn Fn(&dyn Process) -> Result<Value>,
) -> Result<Value> {
    let snap = SNAP.with(|s| s.borrow().clone());
    let in_snapshot = snap.is_some();
    let img = match snap {
        Some(i) => i,
        None => match image::store().current(live, image::MAX_AGE, &stamp) {
            Ok(i) => i,
            Err(e) => {
                eprintln!("[image] {name}: no image ({}): read live", e.code);
                return call(live);
            }
        },
    };
    let k = key(name, args);
    let share = SHARED_READS.contains(&name);
    // the write count before the read: a write during it makes the body unshareable (put under the old count)
    let epoch = image::write_epoch();
    if share {
        if let Some(v) = shared_get(&k, img.date_raw, epoch) {
            if !in_snapshot {
                note_between(name, 0.0, true);
            } else {
                SHARED_HITS.with(|c| c.set(c.get() + 1));
            }
            return Ok(v);
        }
    }
    if !in_snapshot {
        if let Some(v) = image::store().memo_get(&k, img.generation) {
            note_between(name, 0.0, true);
            return Ok(v);
        }
        if let Some(v) = channel_kept_read(name, args, img.date_raw) {
            note_between(name, 0.0, true);
            return Ok(v);
        }
    }
    let began = Instant::now();
    let p = ImageProcess::new(&img, live);
    let p = if in_snapshot { p.traced() } else { p };
    let _ = image::take_bypass();
    let out = image::with_image_mark(|| call(&p));
    let bypassed = image::take_bypass();
    if in_snapshot {
        // a reader that read the live process instead of the image leaves no proof of its input
        let t = p.take_trace().filter(|_| !bypassed);
        TRACE.with(|c| *c.borrow_mut() = t);
    }
    if !in_snapshot {
        note_between(name, ms(began), false);
    }
    match out {
        Ok(v) => {
            if share {
                shared_put(k.clone(), img.date_raw, epoch, &v);
            }
            if !in_snapshot {
                image::store().memo_put(k, img.generation, &v);
            }
            Ok(v)
        }
        Err(e) if is_structural(&e) => {
            image::store().invalidate();
            if in_snapshot {
                return Err(Error::new(
                    "torn_read",
                    format!(
                        "{name} on image {}: {} ({})",
                        img.generation, e.message, e.code
                    ),
                ));
            }
            eprintln!(
                "[image] {name}: {} on image {}: read live",
                e.code, img.generation
            );
            call(live)
        }
        Err(e) => Err(e),
    }
}

/// The image reads made outside a snapshot since the last one (a picture's extra reads): name -> (calls, memo
/// hits, ms). The snapshot's timing row carries and clears them.
static BETWEEN: std::sync::Mutex<BTreeMap<String, (u32, u32, f64)>> =
    std::sync::Mutex::new(BTreeMap::new());

fn note_between(name: &str, ms: f64, memo: bool) {
    let mut b = BETWEEN.lock().unwrap_or_else(|e| e.into_inner());
    let e = b.entry(name.to_string()).or_insert((0, 0, 0.0));
    e.0 += 1;
    e.1 += u32::from(memo);
    e.2 += ms;
}

fn take_between() -> Value {
    let mut b = BETWEEN.lock().unwrap_or_else(|e| e.into_inner());
    let out: Map<String, Value> = std::mem::take(&mut *b)
        .into_iter()
        .map(|(k, (n, memo, t))| {
            (
                k,
                json!({"calls": n, "memo": memo, "ms": (t * 100.0).round() / 100.0}),
            )
        })
        .collect();
    Value::Object(out)
}

/// One timing row per snapshot (stderr, `[snapshot]`): the hour, the total and capture times, per section its
/// milliseconds and how it was answered (`ran`: the reader ran; `kept`: unchanged input, not run; `error`), and the
/// image reads made between this snapshot and the previous one. Pure.
fn timing_row(
    hour: i32,
    total: f64,
    capture: f64,
    sec: &Map<String, Value>,
    how: &Map<String, Value>,
    between: Value,
) -> Value {
    let r2 = |v: &Value| {
        v.as_f64()
            .map_or(Value::Null, |x| json!((x * 100.0).round() / 100.0))
    };
    let sections: Map<String, Value> = sec
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                json!({"ms": r2(v), "how": how.get(k).cloned().unwrap_or(json!("ran"))}),
            )
        })
        .collect();
    json!({"hour": hour, "ms": r2(&json!(total)), "capture_ms": r2(&json!(capture)), "sections": sections, "between": between})
}

/// Whether the picture of game hour `hour` is the first of its game day this process has seen (one `[sections]`
/// row a day).
fn day_turned(hour: i32) -> bool {
    static LAST_DAY: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(i32::MIN);
    let day = hour.div_euclid(24);
    LAST_DAY.swap(day, std::sync::atomic::Ordering::Relaxed) != day
}

/// The daily `[sections]` row (pure): per section how this picture answered it (ran, kept, shared, error), its
/// age in game hours since its reader last ran (`ran_at`: the hour of the image the reader last ran on; a section
/// re-read now is 0) and the age of its facts as the answer dates them (`fact_age_hours`, from `fact`: the hour
/// its body is of; a body confirmed unchanged by its input bytes is 0, a channel section read after the image
/// is negative). `held` lists the sections answered from a kept body; `spread_hours` how far apart the sections'
/// hours are. A section that answered with an error carries the error (code, cause and the reader's message) from
/// `answers`, the picture's section answers, so the row says why.
fn section_ages(
    hour: i32,
    how: &Map<String, Value>,
    ran_at: &BTreeMap<String, i32>,
    fact: &BTreeMap<String, i32>,
    answers: &Map<String, Value>,
) -> Value {
    let mut out = Map::new();
    let mut held = Vec::new();
    for (k, h) in how {
        let kept = h == "kept";
        if kept {
            held.push(k.clone());
        }
        let age = if kept {
            ran_at.get(k).map(|r| hour - r)
        } else {
            Some(0)
        };
        let fact_age = hour - fact.get(k).copied().unwrap_or(hour);
        let mut row = json!({"how": h, "age_hours": age, "fact_age_hours": fact_age});
        if h == "error" {
            row["error"] = answers
                .get(k)
                .and_then(|a| a.get("error"))
                .cloned()
                .unwrap_or_else(
                    || json!({"code": "unknown", "message": "the section answered no error text"}),
                );
        }
        out.insert(k.clone(), row);
    }
    json!({"hour": hour, "day": hour.div_euclid(24), "sections": out, "held": held,
        "spread_hours": fact_spread(hour, fact)})
}

/// The game hour a kept body is of (pure): a body kept on its cadence is of the hour its reader last ran
/// (`ran`); one confirmed by unchanged input bytes is of this image's hour.
fn kept_fact_hour(cadenced: bool, ran: i32, image_hour: i32) -> i32 {
    if cadenced {
        ran
    } else {
        image_hour
    }
}

/// How many game hours apart the sections of one picture are (pure): the image's hour and every section's own.
fn fact_spread(image_hour: i32, fact: &BTreeMap<String, i32>) -> i32 {
    let hours = || fact.values().copied().chain(std::iter::once(image_hour));
    hours().max().unwrap_or(image_hour) - hours().min().unwrap_or(image_hour)
}

fn is_structural(e: &Error) -> bool {
    matches!(
        e.code,
        "torn_read" | "short_read" | "invalid_gui" | "invalid_array" | "read_failed" | "read_bound"
    )
}

/// The sections of contract v1: (section, tool, default arguments).
pub const SECTIONS: &[(&str, &str, &str)] = &[
    ("country", "hoi4_country_status", "{}"),
    ("wars", "hoi4_wars", "{}"),
    ("armies", "hoi4_armies", r#"{"threat":false}"#),
    ("battles", "hoi4_battles", r#"{"limit":40}"#),
    ("supply", "hoi4_supply", r#"{"summary":true}"#),
    ("production", "hoi4_production_lines", r#"{"limit":128}"#),
    ("shortages", "hoi4_production_shortages", "{}"),
    ("stockpile", "hoi4_stockpile", "{}"),
    (
        "construction",
        "hoi4_construction_queue",
        r#"{"limit":128}"#,
    ),
    ("research", "hoi4_research_extras", "{}"),
    ("focus", "hoi4_focus_completed", r#"{"limit":1}"#),
    ("events", "hoi4_events", "{}"),
    ("alerts", "hoi4_alerts", "{}"),
    ("diplomacy", "hoi4_diplomacy_state", "{}"),
    ("fleets", "hoi4_fleets", "{}"),
    ("air", "hoi4_air", "{}"),
    ("commanders", "hoi4_commanders", "{}"),
    ("occupation", "hoi4_occupation", "{}"),
    ("mios", "hoi4_mios", "{}"),
    ("special_projects", "hoi4_special_projects", "{}"),
];

/// Sections not read by one tool: the clock, the order verdicts, and c10 step 4's per-division rows (composed from
/// several reads, see division_section). Only sent when asked for by name.
const DERIVED: &[&str] = &["clock", "orders", "divisions", "signals"];

/// c10 step 5: the typed signals between the kept body and the new one of a section (signals.rs).
fn note_signals(name: &str, kept: Option<&SectionKept>, body: &Value, hour: i32) {
    let Some(k) = kept.filter(|k| k.body_hash != 0 && k.body_hash != section_hash(body)) else {
        return;
    };
    let found = crate::signals::derive(name, &k.body, body);
    if found.is_empty() {
        return;
    }
    let mut st = crate::signals::store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for (kind, facts) in found {
        st.push(hour, kind, facts);
    }
}

/// Sections whose readers also ask the module's channel (their inputs are not all in the image, so
/// an unchanged fingerprint does not prove an unchanged body): always run.
const CHANNEL_SECTIONS: &[&str] = &["wars", "fleets", "mios", "armies"];

/// Sections read from the game's interface objects (the top bar's alert icons): their input
/// bytes did not move when an alert rose or cleared (measured: kept on all but one picture
/// over a month of war), so a kept body is reused only within the game hour it was read in; the
/// read is one short walk (about 2 ms).
const HOURLY_SECTIONS: &[&str] = &["alerts"];

/// Sections re-read on a cadence of game hours, whatever their fingerprint says: (section, hours). Supply moves as the
/// line advances but not within hours, and its full read (every division, province and node) costs ~6 ms at the
/// median and up to ~240 ms on a busy war hour (a 30-day war bed's reads between pictures): read every 3 game hours.
const CADENCED_SECTIONS: &[(&str, i32)] = &[("supply", 3)];

/// The sections the executor's lanes ask sized to the game (`sized: "game"`): (section, arguments, read every
/// page). Battles: every own battle up to the read's maximum; production and construction lines and completed
/// focuses: every page of the collection (a page holds at most the read's maximum).
const GAME_SIZED: &[(&str, &str, bool)] = &[
    ("battles", r#"{"limit":200}"#, false),
    ("production", r#"{"limit":128}"#, true),
    ("construction", r#"{"limit":128}"#, true),
    ("focus", r#"{"limit":100}"#, true),
];

/// Pages read at most for one section (production's offset bound is 2048 lines).
const MAX_PAGES: usize = 17;

fn game_size(name: &str) -> Option<(&'static str, bool)> {
    GAME_SIZED.iter().find(|g| g.0 == name).map(|g| (g.1, g.2))
}

/// The image store's key of a section (pure): a body sized to the game is kept apart from the model-sized one.
fn store_key(name: &str, game: bool) -> String {
    if game {
        format!("{name}@game")
    } else {
        name.to_string()
    }
}

/// Every page of a paged read (`next_offset` until none, at most [`MAX_PAGES`]): the first page's answer with each
/// list the pages share extended by the later pages, `next_offset` of the last page read, and the pages read.
fn all_pages(
    call: &dyn Fn(&str, &Value) -> Result<Value>,
    tool: &str,
    args: &Value,
) -> Result<(Value, usize)> {
    let mut body = call(tool, args)?;
    let mut pages = 1;
    while let Some(next) = body.get("next_offset").and_then(Value::as_u64) {
        if pages >= MAX_PAGES {
            break;
        }
        let mut a = args.clone();
        a["offset"] = json!(next);
        let page = call(tool, &a)?;
        merge_page(&mut body, &page);
        pages += 1;
    }
    Ok((body, pages))
}

/// Appends a later page to the answer so far (pure): every top-level list both hold is extended, a numeric
/// `page_count` is summed, and `next_offset` is the later page's.
fn merge_page(acc: &mut Value, page: &Value) {
    let (Some(a), Some(p)) = (acc.as_object_mut(), page.as_object()) else {
        return;
    };
    for (k, v) in p {
        match (a.get_mut(k), v) {
            (Some(Value::Array(x)), Value::Array(y)) => x.extend(y.iter().cloned()),
            (Some(n), Value::Number(m)) if k == "page_count" => {
                *n = json!(n.as_u64().unwrap_or(0) + m.as_u64().unwrap_or(0));
            }
            _ => {}
        }
    }
    a.insert(
        "next_offset".into(),
        p.get("next_offset").cloned().unwrap_or(Value::Null),
    );
}

/// How a body is still cut short (pure): a paged read with a `next_offset` left, or a read showing fewer items than
/// it counts (`shown` below `battles`). None when it is whole.
fn truncation(body: &Value) -> Option<Value> {
    if let Some(next) = body.get("next_offset").and_then(Value::as_u64) {
        return Some(
            json!({"next_offset": next, "total": body.get("total_count").cloned().unwrap_or(Value::Null)}),
        );
    }
    let shown = body.get("shown").and_then(Value::as_u64)?;
    let total = body.get("battles").and_then(Value::as_u64)?;
    (shown < total).then(|| json!({"shown": shown, "total": total}))
}

/// Whether a once-a-day row for `section` is due (once a game day per key: `[truncated]` rows, keep audits).
fn truncated_today(section: &str, hour: i32) -> bool {
    static LAST: std::sync::Mutex<BTreeMap<String, i32>> = std::sync::Mutex::new(BTreeMap::new());
    let day = hour.div_euclid(24);
    let mut m = LAST.lock().unwrap_or_else(|e| e.into_inner());
    m.insert(section.to_string(), day) != Some(day)
}

/// Whether a kept body of a cadenced section is still young enough for game hour `hour` (pure).
fn cadence_keeps(name: &str, kept_hour: i32, hour: i32) -> bool {
    CADENCED_SECTIONS
        .iter()
        .any(|(n, every)| *n == name && (0..*every).contains(&(hour - kept_hour)))
}

/// Whether a kept section may be reused for an image of game hour `hour` on its fingerprint.
fn keep_allowed(name: &str, kept_hour: i32, hour: i32) -> bool {
    !CHANNEL_SECTIONS.contains(&name) && (!HOURLY_SECTIONS.contains(&name) || kept_hour == hour)
}

/// Game hours a channel section is kept on its token from its reader's run: one, the hour itself. The parts of its body
/// read outside the module (the armies' planning, experience, fuel, exercise, plan lines and march targets) move every
/// war hour: a war bed (q81) kept them up to six hours and its `[consistency]` rows found 839 stale facts in 71 checks,
/// facts the units lane counts fronts and attackers by. Once a game day a kept answer is read again and compared.
const CHANNEL_KEEP_HOURS: i32 = 1;

/// The input token of a channel section at game hour `hour`: the platform's token with the write count (an order
/// of ours may change what the module rows do not show); None without a platform token.
fn channel_input(name: &str, hour: i32) -> Option<u64> {
    if !CHANNEL_SECTIONS.contains(&name) {
        return None;
    }
    let t = image::channel_token(name, Some(hour))?;
    // the armies rows change only by writes that may change the armies (an order of research leaves them)
    let writes = if name == "armies" {
        image::army_write_epoch()
    } else {
        image::write_epoch()
    };
    Some(t.rotate_left(17) ^ writes.wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

/// Whether a kept channel section answers at `hour` on its token (pure): the same token, its reader run at most
/// `CHANNEL_KEEP_HOURS - 1` game hours before.
fn channel_keeps(k: &SectionKept, token: Option<u64>, hour: i32) -> bool {
    let Some(t) = token else { return false };
    k.body_hash != 0
        && k.input
            .as_ref()
            .is_some_and(|(reads, fp)| reads.is_empty() && *fp == t)
        && (0..CHANNEL_KEEP_HOURS).contains(&(hour - k.hour))
}

/// A between-picture read of a channel section's tool with the section's own arguments, answered from the kept
/// section while its token holds (the lanes' armies reads between pictures).
fn channel_kept_read(name: &str, args: &Value, hour: i32) -> Option<Value> {
    let (section, _, raw) = SECTIONS
        .iter()
        .find(|s| s.1 == name && CHANNEL_SECTIONS.contains(&s.0))?;
    if serde_json::from_str::<Value>(raw).ok().as_ref() != Some(args) {
        return None;
    }
    let kept = image::store().section(section)?;
    let token = channel_input(section, hour);
    channel_keeps(&kept, token, hour).then_some(kept.body)
}

/// The `[consistency]` row (pure): a body kept on its token against the reader's body read again at the bound.
/// Every difference is a fault of the token (a fact of the body that the token does not cover).
fn consistency_row(name: &str, hour: i32, kept: &SectionKept, fresh: &Value) -> Value {
    let mut paths = Vec::new();
    let n = differences(&kept.body, fresh, "", &mut paths);
    json!({"hour": hour, "section": name, "kept_hours": hour - kept.hour, "differences": n, "fault": n > 0,
        "paths": paths})
}

/// Leaf differences between two bodies (pure): their count and the first eight JSON pointers (a reader's kept body
/// against a new read of the same input, for `[consistency]` rows).
pub fn json_differences(a: &Value, b: &Value) -> (usize, Vec<String>) {
    let mut paths = Vec::new();
    let n = differences(a, b, "", &mut paths);
    (n, paths)
}

/// Leaf differences between two bodies (pure): their count, and the first eight JSON pointers in `paths`.
fn differences(a: &Value, b: &Value, at: &str, paths: &mut Vec<String>) -> usize {
    let one = |paths: &mut Vec<String>, p: String| {
        if paths.len() < 8 {
            paths.push(p);
        }
        1
    };
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: BTreeSet<&String> =
                x.keys().chain(y.keys()).filter(|k| !is_stamp(k)).collect();
            let mut n = 0;
            for k in keys {
                let p = format!("{at}/{k}");
                n += match (x.get(k), y.get(k)) {
                    (Some(u), Some(v)) => differences(u, v, &p, paths),
                    _ => one(paths, p),
                };
            }
            n
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            let mut n = 0;
            for (i, (u, v)) in x.iter().zip(y).enumerate() {
                n += differences(u, v, &format!("{at}/{i}"), paths);
            }
            n
        }
        _ if a == b => 0,
        _ => one(paths, at.to_string()),
    }
}

/// Whether a body's key is a stamp of the read rather than a fact of the game (pure): a time (`ms`, `*_ms`), the
/// read's `freshness`, an age (`age_*`) or the date it was seen at (`seen_at`).
fn is_stamp(key: &str) -> bool {
    key == "ms"
        || key.ends_with("_ms")
        || key == "freshness"
        || key.starts_with("age_")
        || key == "seen_at"
}

/// The hash a section's change is judged by (pure): its body without the read's stamps at any depth, so two reads of
/// an unchanged game hash equal (a body carrying its read time counted as changed on every picture, which defeats
/// every keep and the changed/unchanged rates).
fn section_hash(body: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    fn feed(v: &Value, h: &mut std::collections::hash_map::DefaultHasher) {
        match v {
            Value::Object(m) => {
                0xA1u8.hash(h);
                for (k, x) in m.iter().filter(|(k, _)| !is_stamp(k)) {
                    k.hash(h);
                    feed(x, h);
                }
                0xA2u8.hash(h);
            }
            Value::Array(a) => {
                0xB1u8.hash(h);
                a.len().hash(h);
                for x in a {
                    feed(x, h);
                }
            }
            other => other.to_string().hash(h),
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    feed(body, &mut h);
    // 0 means "nothing kept" to the keep checks
    h.finish().max(1)
}

/// The game hour of the newest image (None before the first capture).
fn live_hour() -> Option<i32> {
    image::store().hour()
}

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 10000.0).round() / 10.0
}

/// `hoi4_snapshot` (contract section 1). `clock` is the server's own overview (date, speed, paused);
/// `call` runs one read tool through the server (visibility rule included).
pub fn snapshot(
    live: &(dyn Process + Sync),
    args: &Map<String, Value>,
    clock: &dyn Fn() -> Result<Value>,
    call: &(dyn Fn(&str, &Value) -> Result<Value> + Sync),
) -> Result<Value> {
    for k in args.keys() {
        if ![
            "sections",
            "since",
            "max_age_ms",
            "args",
            "same_hour",
            "view",
            "sized",
        ]
        .contains(&k.as_str())
        {
            return Err(Error::new(
                "invalid_arguments",
                format!(
                    "hoi4_snapshot takes sections, since, max_age_ms, args, same_hour, view, sized; not {k}"
                ),
            ));
        }
    }
    let began = Instant::now();
    let wanted: Vec<&str> = match args.get("sections") {
        None => SECTIONS.iter().map(|s| s.0).chain(["clock"]).collect(),
        Some(Value::Array(a)) => {
            let mut v = Vec::new();
            for x in a {
                let s = x.as_str().ok_or_else(|| {
                    Error::new("invalid_arguments", "sections must be section names")
                })?;
                if !DERIVED.contains(&s) && !SECTIONS.iter().any(|t| t.0 == s) {
                    return Err(Error::new(
                        "invalid_arguments",
                        format!("unknown section {s}"),
                    ));
                }
                v.push(s);
            }
            v
        }
        Some(_) => return Err(Error::new("invalid_arguments", "sections must be an array")),
    };
    let since = args.get("since").and_then(Value::as_object);
    // the executor's lanes ask sections sized to the game, not pages capped for a language model
    let sized = match args.get("sized") {
        None => false,
        Some(v) if v == "game" => true,
        Some(_) => return Err(Error::new("invalid_arguments", "sized must be \"game\"")),
    };
    let max_age = Duration::from_millis(
        args.get("max_age_ms")
            .and_then(Value::as_u64)
            .unwrap_or(250)
            .clamp(0, 10_000),
    );
    let t = Instant::now();
    let img = image::store().current(live, max_age, &stamp).map_err(|e| {
        if e.code == "torn_read" {
            e
        } else {
            Error::new(
                if e.code == "process_absent" || e.code == "ownership_changed" {
                    e.code
                } else {
                    "stale_image"
                },
                format!(
                    "no image younger than {} ms: {}",
                    max_age.as_millis(),
                    e.message
                ),
            )
        }
    })?;
    let capture_ms = ms(t);
    let clock_body = clock()?;
    // the hour's main-thread module reads in one job, before the sections that ask them (macOS module); only for a
    // picture with those sections (a clock-only snapshot leaves the hour's bundle alone)
    let wants_bundle = wanted
        .iter()
        .any(|s| matches!(*s, "armies" | "wars" | "divisions"));
    let mut bundle_ms = 0.0;
    let mut sections = Map::new();
    let mut sec_ms = Map::new();
    let mut how = Map::new();
    // per section the game hour its body is of (a cadence-kept body: when its reader last ran; a channel
    // section: the live hour after its read)
    let mut fact_hour: BTreeMap<String, i32> = BTreeMap::new();
    // per section read this picture: whether its body differs from the kept one (the change rate, measured)
    let mut changed: BTreeMap<String, bool> = BTreeMap::new();
    if wanted.contains(&"clock") {
        let kept = image::store().section("clock");
        let h = section_hash(&clock_body);
        let counter = match &kept {
            Some(k) if k.body_hash == h => k.counter,
            Some(k) => k.counter + 1,
            None => 1,
        };
        image::store().put_section(
            "clock",
            SectionKept {
                counter,
                body_hash: h,
                body: clock_body.clone(),
                input: None,
                generation: img.generation,
                hour: img.date_raw,
            },
        );
        sections.insert(
            "clock".into(),
            section_value(counter, since, "clock", &clock_body, img.date_raw),
        );
    }
    // every other section: each on a thread of its own (the readers share nothing a picture writes; a section's
    // trace, image and shared-read count are its thread's), joined in the asked order
    let jobs: Vec<&'static str> = wanted
        .iter()
        .filter(|n| !matches!(**n, "orders" | "signals" | "clock"))
        .filter_map(|n| {
            SECTIONS
                .iter()
                .map(|s| s.0)
                .chain(DERIVED.iter().copied())
                .find(|s| s == n)
        })
        .collect();
    let ctx = SectionCtx {
        live,
        img: &img,
        args,
        since,
        sized,
        call,
    };
    let mut bundle = || {
        let t = Instant::now();
        if wants_bundle {
            image::picture_started(Some(img.date_raw));
        }
        bundle_ms = ms(t);
    };
    let outs: Vec<SectionOut> = if jobs.len() > 1 && picture_threads() {
        std::thread::scope(|s| {
            let ctx = &ctx;
            // the sections that read no module part of the bundle start at once, beside the bundle's wait for the
            // game's main thread; the others after it (they take their module reads from its answer)
            let spawn = |n: &'static str| s.spawn(move || run_section(ctx, n));
            let mut handles: Vec<Option<_>> = jobs
                .iter()
                .map(|&n| BESIDE_BUNDLE.contains(&n).then(|| spawn(n)))
                .collect();
            bundle();
            for (h, &n) in handles.iter_mut().zip(&jobs) {
                if h.is_none() {
                    *h = Some(spawn(n));
                }
            }
            handles
                .into_iter()
                .zip(&jobs)
                .map(|(h, &n)| {
                    h.and_then(|h| h.join().ok())
                        .unwrap_or_else(|| SectionOut::panicked(n, ctx.img.date_raw))
                })
                .collect()
        })
    } else {
        bundle();
        jobs.iter().map(|&n| run_section(&ctx, n)).collect()
    };
    sec_ms.insert("bundle".into(), json!(bundle_ms));
    for o in outs {
        sec_ms.insert(o.name.clone(), json!(o.ms));
        if let Some(h) = o.how {
            how.insert(o.name.clone(), json!(h));
        }
        if let Some(h) = o.fact_hour {
            fact_hour.insert(o.name.clone(), h);
        }
        if let Some(c) = o.changed {
            changed.insert(o.name.clone(), c);
        }
        sections.insert(o.name, o.value);
    }
    // the verdicts of orders posted before this image (CONTRACT v2 item 4)
    let waiting = pending().len();
    if wanted.contains(&"orders") || waiting > 0 || pending().has_delivered() {
        let st = Instant::now();
        // the verdicts go only to a requester that asked for the orders section (each exactly once); another
        // picture still looks at the waiting orders but leaves their verdicts for it
        let body = judge_pending_for(
            img.generation,
            img.date_raw,
            call,
            wanted.contains(&"orders"),
        );
        sec_ms.insert("orders".into(), json!(ms(st)));
        let changed = body["verdicts"].as_array().is_some_and(|v| !v.is_empty());
        sections.insert(
            "orders".into(),
            json!({"counter": img.generation, "changed": changed, "body": body, "hour": img.date_raw,
                "items": body["verdicts"].as_array().map(Vec::len)}),
        );
    }
    if wanted.contains(&"signals") {
        let body = crate::signals::store()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .body();
        let seq = body["last_seq"].as_u64().unwrap_or(0);
        sections.insert(
            "signals".into(),
            section_value(seq, since, "signals", &body, img.date_raw),
        );
    }
    let total_ms = ms(began);
    let mut row = timing_row(
        img.date_raw,
        total_ms,
        capture_ms,
        &sec_ms,
        &how,
        take_between(),
    );
    // how many game hours apart the sections of this picture are (0: all of the image's hour)
    row["spread_hours"] = json!(fact_spread(img.date_raw, &fact_hour));
    // the sections read this picture whose body changed since the kept one, and those read unchanged
    row["changed"] = json!(changed
        .iter()
        .filter(|c| *c.1)
        .map(|c| c.0)
        .collect::<Vec<_>>());
    row["unchanged"] = json!(changed
        .iter()
        .filter(|c| !*c.1)
        .map(|c| c.0)
        .collect::<Vec<_>>());
    eprintln!("[snapshot] {row}");
    let waits = std::mem::take(&mut *SECTION_WAIT.lock().unwrap_or_else(|e| e.into_inner()));
    if !waits.is_empty() {
        eprintln!(
            "[section_wait] {}",
            json!({"hour": img.date_raw, "threads": picture_threads(), "sections": waits})
        );
    }
    // once per game day: every section's age (game hours since its reader last ran) and whether it was re-read or
    // held, so a section held stale is read in the log, never guessed
    if day_turned(img.date_raw) {
        let answered: Map<String, Value> = sec_ms
            .keys()
            .filter(|k| *k != "bundle")
            .map(|k| {
                (
                    k.clone(),
                    how.get(k).cloned().unwrap_or_else(|| json!("ran")),
                )
            })
            .collect();
        let ran_at: BTreeMap<String, i32> = answered
            .keys()
            .filter_map(|k| {
                let kept = |key: &str| image::store().section(key).map(|s| (k.clone(), s.hour));
                if sized {
                    kept(&store_key(k, true)).or_else(|| kept(k))
                } else {
                    kept(k)
                }
            })
            .collect();
        eprintln!(
            "[sections] {}",
            section_ages(img.date_raw, &answered, &ran_at, &fact_hour, &sections)
        );
    }
    let clock_fields = &clock_body;
    Ok(json!({
        "schema": 1,
        "view": crate::image::view(),
        "build": clock_fields.get("build_id").cloned().unwrap_or(Value::Null),
        "date": clock_fields.get("date").cloned().unwrap_or(Value::Null),
        "date_raw": img.date_raw,
        "speed": clock_fields.get("speed").cloned().unwrap_or(Value::Null),
        "paused": clock_fields.get("paused").cloned().unwrap_or(Value::Null),
        "image": img.summary(),
        // single_player, host, client or unknown: whether the runtime owns the clock (only in single player)
        "session": session(),
        "ms": {"total": total_ms, "capture": capture_ms, "sections": sec_ms},
        "sections": sections,
    }))
}

/// What a picture's section reader needs (shared by the section threads).
struct SectionCtx<'a> {
    live: &'a (dyn Process + Sync),
    img: &'a Arc<image::Image>,
    args: &'a Map<String, Value>,
    since: Option<&'a Map<String, Value>>,
    sized: bool,
    call: &'a (dyn Fn(&str, &Value) -> Result<Value> + Sync),
}

/// One section's part of the picture: its entry, its ms, how it was answered (None = ran), the game hour its facts
/// are of and whether its body changed since the kept one (None = not read this picture).
struct SectionOut {
    name: String,
    value: Value,
    ms: f64,
    how: Option<&'static str>,
    fact_hour: Option<i32>,
    changed: Option<bool>,
}

impl SectionOut {
    /// A section whose reader panicked: no body, said as an error (the picture's other sections stand).
    fn panicked(name: &str, hour: i32) -> SectionOut {
        SectionOut {
            name: name.into(),
            value: json!({"counter": 0, "changed": false, "body": null, "hour": hour,
                "error": {"code": "not_available", "cause": "reader_panicked", "message": "the section's reader panicked"}}),
            ms: 0.0,
            how: Some("error"),
            fact_hour: None,
            changed: None,
        }
    }
}

/// Sections whose readers take nothing from the hour's module bundle (memory reads only): they run beside its wait.
const BESIDE_BUNDLE: &[&str] = &[
    "country",
    "production",
    "shortages",
    "stockpile",
    "construction",
    "research",
    "alerts",
    "air",
    "battles",
    "supply",
    "focus",
];

/// Whether a picture reads its sections on threads of their own (`HOI4_PICTURE_THREADS=0`: one after another).
fn picture_threads() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("HOI4_PICTURE_THREADS").map_or(true, |v| v != "0"))
}

/// Read one section of a picture (on the calling thread: the image, trace and shared-read count are its own).
fn run_section(ctx: &SectionCtx<'_>, name: &str) -> SectionOut {
    let (wall, cpu) = (Instant::now(), thread_cpu_ms());
    let _ = image::take_miss_reads();
    let out = if name == "divisions" {
        divisions_section(ctx)
    } else {
        tool_section(ctx, name)
    };
    // where the section's time went on its thread: on the CPU, in live reads of what the image missed, or waiting
    let (misses, miss_ms) = image::take_miss_reads();
    let (wall, cpu) = (ms(wall), thread_cpu_ms() - cpu);
    let row = json!({"wall": r2f(wall), "cpu": r2f(cpu), "miss_ms": r2f(miss_ms), "misses": misses,
        "wait": r2f((wall - cpu.max(miss_ms)).max(0.0))});
    SECTION_WAIT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(name.to_string(), row);
    out
}

static SECTION_WAIT: std::sync::Mutex<BTreeMap<String, Value>> =
    std::sync::Mutex::new(BTreeMap::new());

fn r2f(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// This thread's CPU time in ms (0 where the clock is not available).
#[cfg(not(unix))]
fn thread_cpu_ms() -> f64 {
    0.0
}

/// This thread's CPU time in ms (0 where the clock is not available).
#[cfg(unix)]
fn thread_cpu_ms() -> f64 {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes one timespec into `t`, a valid local
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) } != 0 {
        return 0.0;
    }
    t.tv_sec as f64 * 1000.0 + t.tv_nsec as f64 / 1e6
}

/// The divisions section: composed from several reads (division_section), never kept.
fn divisions_section(ctx: &SectionCtx<'_>) -> SectionOut {
    let (img, name) = (ctx.img, "divisions");
    let st = Instant::now();
    SNAP.with(|s| *s.borrow_mut() = Some(img.clone()));
    SHARED_HITS.with(|c| c.set(0));
    let got = if picture_threads() {
        // the battles read beside the supply read (each on the picture's image), then the controllers
        std::thread::scope(|s| {
            let battles = s.spawn(|| {
                SNAP.with(|s| *s.borrow_mut() = Some(img.clone()));
                SHARED_HITS.with(|c| c.set(0));
                let b = (ctx.call)(
                    crate::division_section::BATTLES_TOOL,
                    &crate::division_section::battles_args(),
                );
                SNAP.with(|s| *s.borrow_mut() = None);
                (b.ok(), SHARED_HITS.with(|c| c.replace(0)))
            });
            let supply = (ctx.call)("hoi4_supply", &json!({"summary": false}));
            let (battles, hits) = battles.join().unwrap_or((None, 0));
            SHARED_HITS.with(|c| c.set(c.get() + hits));
            supply.and_then(|supply| {
                crate::division_section::body_from(img.date_raw, supply, battles, ctx.call)
            })
        })
    } else {
        crate::division_section::body(img.date_raw, ctx.call)
    };
    SNAP.with(|s| *s.borrow_mut() = None);
    let how = (SHARED_HITS.with(|c| c.replace(0)) > 0).then_some("shared");
    let ms = ms(st);
    match got {
        Ok(body) => {
            let kept = image::store().section(name);
            note_signals(name, kept.as_ref(), &body, img.date_raw);
            let h = section_hash(&body);
            let counter = match &kept {
                Some(k) if k.body_hash == h => k.counter,
                Some(k) => k.counter + 1,
                None => 1,
            };
            let changed = kept.as_ref().is_none_or(|k| k.body_hash != h);
            image::store().put_section(
                name,
                SectionKept {
                    counter,
                    body_hash: h,
                    body: body.clone(),
                    input: None,
                    generation: img.generation,
                    hour: img.date_raw,
                },
            );
            SectionOut {
                name: name.into(),
                value: section_value(counter, ctx.since, name, &body, img.date_raw),
                ms,
                how,
                fact_hour: None,
                changed: Some(changed),
            }
        }
        Err(e) => SectionOut {
            name: name.into(),
            value: json!({"counter": 0, "changed": false, "body": null, "hour": img.date_raw,
                "error": {"code": "not_available", "cause": e.code, "message": e.message}}),
            ms,
            how,
            fact_hour: None,
            changed: None,
        },
    }
}

/// A section read by one tool: kept on its cadence, its fingerprint or its channel token, read otherwise.
fn tool_section(ctx: &SectionCtx<'_>, name: &str) -> SectionOut {
    let (img, args, since) = (ctx.img, ctx.args, ctx.since);
    let (_, tool, raw) = SECTIONS.iter().find(|s| s.0 == name).copied().unwrap();
    let mut a: Value = serde_json::from_str(raw).unwrap_or_else(|_| json!({}));
    // sized to the game: the lanes' arguments, kept apart from the model-sized body of the same section
    let game = if ctx.sized { game_size(name) } else { None };
    if let Some((g, _)) = game {
        if let Ok(Value::Object(g)) = serde_json::from_str::<Value>(g) {
            for (k, v) in g {
                a[k] = v;
            }
        }
    }
    let key = store_key(name, game.is_some());
    if let Some(Value::Object(extra)) = args.get("args").and_then(|x| x.get(name)) {
        for (k, v) in extra {
            a[k] = v.clone();
        }
    }
    let st = Instant::now();
    let kept = image::store().section(&key).filter(|k| k.body_hash != 0);
    let own_args = args.get("args").and_then(|x| x.get(name)).is_some();
    // kept on its cadence: the body is of the hour its reader last ran
    let cadenced = !own_args
        && kept
            .as_ref()
            .is_some_and(|k| cadence_keeps(name, k.hour, img.date_raw));
    // unchanged input bytes (same arguments): the reader is not run at all, and the body is confirmed as of
    // this image
    let confirmed = !own_args
        && !cadenced
        && kept.as_ref().is_some_and(|k| {
            keep_allowed(name, k.hour, img.date_raw)
                && k.input
                    .as_ref()
                    .is_some_and(|(reads, fp)| image::fingerprint(img, reads) == Some(*fp))
        });
    // a channel section whose module input has a token (the macOS armies rows) is kept while the token and the
    // write count stand, within the hour its reader ran
    let token = if own_args || cadenced || confirmed {
        None
    } else {
        channel_input(name, img.date_raw)
    };
    let keeps = kept
        .as_ref()
        .is_some_and(|k| channel_keeps(k, token, img.date_raw));
    // once a game day a body its token would keep is read again and compared with the kept one (`[consistency]`)
    let recheck = keeps && truncated_today(&format!("audit:{name}"), img.date_raw);
    let by_token = keeps && !recheck;
    if cadenced || confirmed || by_token {
        let k = kept.unwrap();
        // a token-kept body: its parts read outside the module are of the hour its reader ran
        let hour = kept_fact_hour(cadenced || by_token, k.hour, img.date_raw);
        return SectionOut {
            name: name.into(),
            value: section_value(k.counter, since, name, &k.body, hour),
            ms: ms(st),
            how: Some("kept"),
            fact_hour: Some(hour),
            changed: None,
        };
    }
    SNAP.with(|s| *s.borrow_mut() = Some(img.clone()));
    TRACE.with(|c| *c.borrow_mut() = None);
    SHARED_HITS.with(|c| c.set(0));
    let (got, pages) = match game {
        Some((_, true)) => match all_pages(ctx.call, tool, &a) {
            Ok((b, n)) => (Ok(b), n),
            Err(e) => (Err(e), 1),
        },
        _ => ((ctx.call)(tool, &a), 1),
    };
    SNAP.with(|s| *s.borrow_mut() = None);
    // a body read in several pages is never kept on a trace (the trace holds the last page's reads only)
    let trace = TRACE.with(|c| c.borrow_mut().take()).filter(|_| pages == 1);
    let mut how = (SHARED_HITS.with(|c| c.replace(0)) > 0).then_some("shared");
    // a channel section is read live by the module (its own main-thread job): its hour is the live
    // hour right after; an image section's hour is the image's
    let hour = if CHANNEL_SECTIONS.contains(&name) {
        stamp(ctx.live).unwrap_or(img.date_raw)
    } else {
        img.date_raw
    };
    let took = ms(st);
    match got {
        Ok(body) => {
            note_signals(name, kept.as_ref(), &body, hour);
            let h = section_hash(&body);
            let counter = match &kept {
                Some(k) if k.body_hash == h => k.counter,
                Some(k) => k.counter + 1,
                None => 1,
            };
            let changed = kept.as_ref().is_none_or(|k| k.body_hash != h);
            if recheck {
                if let Some(k) = kept.as_ref() {
                    eprintln!(
                        "[consistency] {}",
                        consistency_row(name, img.date_raw, k, &body)
                    );
                }
            }
            let input = match token {
                // a channel section's input is its token (no image reads)
                Some(t) => Some((Vec::new(), t)),
                None => trace
                    .and_then(image::Trace::into_reads)
                    .and_then(|reads| image::fingerprint(img, &reads).map(|fp| (reads, fp))),
            };
            image::store().put_section(
                &key,
                SectionKept {
                    counter,
                    body_hash: h,
                    body: body.clone(),
                    input,
                    generation: img.generation,
                    hour: img.date_raw,
                },
            );
            let mut v = section_value(counter, since, name, &body, hour);
            if let Some(t) = truncation(&body) {
                if game.is_some() && truncated_today(name, img.date_raw) {
                    eprintln!(
                        "[truncated] {}",
                        json!({"hour": img.date_raw, "section": name, "pages": pages, "cut": t})
                    );
                }
                v["truncated"] = t;
            }
            SectionOut {
                name: name.into(),
                value: v,
                ms: took,
                how,
                fact_hour: Some(hour),
                changed: Some(changed),
            }
        }
        Err(e) => {
            how = Some("error");
            let counter = kept.as_ref().map_or(0, |k| k.counter);
            let code = if is_structural(&e) || e.code == "torn_read" {
                "torn_read"
            } else {
                "not_available"
            };
            SectionOut {
                name: name.into(),
                value: json!({"counter": counter, "changed": false, "body": null, "hour": hour,
                    "error": {"code": code, "cause": e.code, "message": e.message}}),
                ms: took,
                how,
                fact_hour: Some(hour),
                changed: None,
            }
        }
    }
}

/// One section of the answer: its counter, its own game hour (the raw date its bytes are of) and its
/// item count (the length of the body's first top-level list; null when it has none), so a consumer
/// can drop one section alone when its hour or count disagrees with what it expects.
fn section_value(
    counter: u64,
    since: Option<&Map<String, Value>>,
    name: &str,
    body: &Value,
    hour: i32,
) -> Value {
    let held = since.and_then(|s| s.get(name)).and_then(Value::as_u64) == Some(counter);
    let items = items(body);
    if held {
        json!({"counter": counter, "changed": false, "body": null, "hour": hour, "items": items})
    } else {
        json!({"counter": counter, "changed": true, "body": body, "hour": hour, "items": items})
    }
}

fn items(body: &Value) -> Option<usize> {
    match body {
        Value::Array(a) => Some(a.len()),
        Value::Object(o) => o.values().find_map(|v| v.as_array().map(Vec::len)),
        _ => None,
    }
}

/// The order kinds a batch takes (each has an in-process route); any other is refused at once.
pub const BATCH_ORDERS: &[&str] = &[
    "hoi4_army_move",
    "hoi4_army_front",
    "hoi4_army_offensive",
    "hoi4_army_area_defense",
    "hoi4_army_detach",
    "hoi4_army_plan",
    "hoi4_army_split",
    "hoi4_army_merge",
    // a defender's fallback line by the game's own command (orders2.fallback) when the order names its provinces;
    // without them the tool's mouse path is refused ui_route_only here and the order goes alone (a war bed: an army's
    // fallback waited on the input queue while its army's younger orders waited behind it)
    "hoi4_army_fallback",
    // army structure by the game's own commands (family units): a new group of existing armies, armies into an
    // existing group, a commander or field marshal. A group made in this batch exists only after the game runs the
    // command: its field marshal goes in a later batch.
    "hoi4_army_group_create",
    // unassigned divisions of a state into the army standing there, or a new army of them (units.transfer /
    // units.new_army)
    "hoi4_army_assign",
    // a new army of the state's unassigned divisions (units.new_army); absorb_existing keeps the mouse path
    "hoi4_army_create",
    "hoi4_army_commander",
    // a landing of named divisions by the game's own commands (orders2 invasion source and target); a landing by
    // army goes by the plan bar and is refused ui_route_only here
    "hoi4_naval_invasion",
    // by the game's own commands only, no mouse path: a paradrop (orders2 source, target, execute) and the land
    // specials (strategic redeployment, railway guns, scorched earth, tactics; family typed_land). Each keeps its own
    // gate (paradrop_unvalidated, the family switch) inside a batch as alone.
    "hoi4_paradrop",
    "hoi4_land_special",
    "hoi4_air_mission",
    "hoi4_air_hold",
    "hoi4_air_rebase",
    "hoi4_production_add",
    "hoi4_production_set",
    "hoi4_production_priority",
    "hoi4_construction_add",
    "hoi4_research_start",
    "hoi4_focus_start",
    "hoi4_politics_choose",
    "hoi4_decision_take",
    "hoi4_diplomacy_act",
    "hoi4_train",
    // the training lines without a location get one by the location command (family training); no mouse path in a batch
    "hoi4_deploy_locations",
    "hoi4_railway_build",
    "hoi4_fleet_mission",
    "hoi4_fleet_region",
    "hoi4_mio_trait",
    "hoi4_special_project_assign",
    // the clock by the module's set_game_speed (no key, no window); without the module it is refused
    // ui_route_only like every input path in a batch
    "hoi4_time",
];

/// `hoi4_orders` (contract section 2). `call` runs one order tool through the server (guards included);
/// it runs with every input refused (crate::image::without_ui), so a path that would click is refused
/// `ui_route_only` instead.
pub fn orders(
    args: &Map<String, Value>,
    call: &dyn Fn(&str, &Value) -> Result<Value>,
) -> Result<Value> {
    orders_on_lanes(args, call, &|_, _| false, image::flusher())
}

/// `hoi4_orders` with the server's lane probe: `lane(tool, args)` says the order runs beside the shared input
/// controller (the module lane: it never waits for an input order's UI run). The orders it does not take would
/// wait for that controller: they run apart, after the lane's orders and their post, so no lane order waits behind
/// one of them (a recorded war: a batch of 15 took 8,735 ms, the module 17 ms, all of it a train order waiting for
/// the input). An order of the same army, wing, fleet or state as an earlier one run apart runs apart too, behind
/// it (its order kept). The answer's rows keep the batch's order.
pub fn orders_on_lanes(
    args: &Map<String, Value>,
    call: &dyn Fn(&str, &Value) -> Result<Value>,
    lane: &dyn Fn(&str, &Value) -> bool,
    flusher: Option<image::Flusher>,
) -> Result<Value> {
    // one durable sync of the journal per module write and one at the end, instead of one per receipt
    let (out, synced) = with_group_sync(|| orders_grouped(args, call, lane, flusher));
    synced.map_err(|e| {
        Error::new(
            "invalid_journal",
            format!("the batch's receipts were not made durable: {e}"),
        )
    })?;
    out
}

thread_local! {
    /// Inside a batch: the journal files written since the last durable sync (key: the writer's own handle address).
    static GROUP_SYNC: std::cell::RefCell<Option<Vec<(usize, std::fs::File)>>> =
        const { std::cell::RefCell::new(None) };
}

/// Inside a batch (`hoi4_orders`), a journal record's durable sync waits for the group: the next request that may
/// change the game (`sync_deferred`, called by the module channel before every write) or the batch's end. A record
/// is still durable before anything of its order reaches the game, and before the batch answers; a full sync costs
/// about 3 ms on this Mac and each order wrote two or three records. Outside a batch: false (sync now).
pub fn defer_sync(key: usize, file: &std::fs::File) -> std::io::Result<bool> {
    GROUP_SYNC.with(|g| {
        let mut g = g.borrow_mut();
        let Some(list) = g.as_mut() else {
            return Ok(false);
        };
        if !list.iter().any(|(k, _)| *k == key) {
            list.push((key, file.try_clone()?));
        }
        Ok(true)
    })
}

/// Make every journal record this thread's batch wrote durable now (before a request that may change the game).
pub fn sync_deferred() -> std::io::Result<()> {
    let files = GROUP_SYNC.with(|g| g.borrow_mut().as_mut().map(std::mem::take));
    for (_, f) in files.into_iter().flatten() {
        f.sync_all()?;
    }
    Ok(())
}

/// Run `f` with the journal's syncs grouped; the group is synced when `f` ends (its error second).
pub(crate) fn with_group_sync<T>(f: impl FnOnce() -> T) -> (T, std::io::Result<()>) {
    let was = GROUP_SYNC.with(|g| g.replace(Some(Vec::new())));
    let out = f();
    let synced = sync_deferred();
    GROUP_SYNC.with(|g| g.replace(was));
    (out, synced)
}

fn orders_grouped(
    args: &Map<String, Value>,
    call: &dyn Fn(&str, &Value) -> Result<Value>,
    lane: &dyn Fn(&str, &Value) -> bool,
    flusher: Option<image::Flusher>,
) -> Result<Value> {
    for k in args.keys() {
        if !["orders", "verify_ms", "verify", "lease_token", "request_id"].contains(&k.as_str()) {
            return Err(Error::new(
                "invalid_arguments",
                format!(
                    "hoi4_orders takes orders, verify, verify_ms, lease_token, request_id; not {k}"
                ),
            ));
        }
    }
    let lease = args
        .get("lease_token")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new("invalid_arguments", "lease_token required"))?;
    let rid = args
        .get("request_id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new("invalid_arguments", "request_id required"))?;
    let list = args
        .get("orders")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty() && a.len() <= 256)
        .ok_or_else(|| Error::new("invalid_arguments", "orders: 1 to 256 orders"))?;
    // CONTRACT v2 item 4: verdicts come from the next newer snapshot (the `orders` section);
    // `verify:"wait"` keeps each tool's own settlement window (the v1 behaviour)
    let wait = match args.get("verify").and_then(Value::as_str) {
        None | Some("next_snapshot") => false,
        Some("wait") => true,
        Some(_) => {
            return Err(Error::new(
                "invalid_arguments",
                "verify: next_snapshot or wait",
            ))
        }
    };
    let issued_hour = live_hour();
    let began = Instant::now();
    let mut results: Vec<Value> = Vec::with_capacity(list.len());
    let mut seen = std::collections::HashSet::new();
    // the orders to run: (index in results, id, tool, its arguments, the joined id); refusals are final rows now
    let mut runs: Vec<(usize, String, String, Value, String)> = Vec::new();
    for (i, o) in list.iter().enumerate() {
        let id = o
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("o{}", i + 1));
        let tool = o.get("tool").and_then(Value::as_str).unwrap_or_default();
        if !seen.insert(id.clone()) {
            results.push(
                json!({"id": id, "tool": tool, "result": "refused", "code": "invalid_arguments",
                "message": "an order id appears twice in the batch"}),
            );
            continue;
        }
        if !BATCH_ORDERS.contains(&tool) {
            results.push(json!({"id": id, "tool": tool, "result": "refused", "code": "ui_route_only",
                "message": format!("{tool} has no in-process route in a batch; send it alone (it needs an in-process command first)")}));
            continue;
        }
        let mut a = match o.get("args") {
            Some(Value::Object(m)) => m.clone(),
            None => Map::new(),
            Some(_) => {
                results.push(json!({"id": id, "tool": tool, "result": "refused", "code": "invalid_arguments", "message": "args must be an object"}));
                continue;
            }
        };
        a.insert("lease_token".into(), json!(lease));
        let joined = format!("{rid}:{id}");
        a.insert("request_id".into(), json!(tool_request_id(&joined)));
        if ["hoi4_air_mission", "hoi4_air_hold", "hoi4_air_attach"].contains(&tool) {
            a.entry("no_mouse").or_insert(json!(true));
        }
        runs.push((
            results.len(),
            id,
            tool.to_string(),
            Value::Object(a),
            joined,
        ));
        results.push(Value::Null);
    }
    // the lane's orders first and posted together; the ones that wait for the input controller apart, after
    let apart = apart_of(
        &runs
            .iter()
            .map(|(_, _, t, a, _)| (t.as_str(), a))
            .collect::<Vec<_>>(),
        lane,
    );
    let (first, second): (Vec<_>, Vec<_>) = runs
        .into_iter()
        .zip(apart.iter().copied())
        .partition(|(_, apart)| !apart);
    let passes = [first, second];
    let mut posted = 0;
    // per result: its pending entry, the range of its collected module posts and the pass that posted it
    let mut waits: Vec<Option<(Pending, std::ops::Range<usize>, usize)>> = Vec::new();
    waits.resize_with(results.len(), || None);
    // c10 step 2: the module posts of single-shot ops are collected and sent in one request (one frame) per pass
    let batching = !wait && flusher.is_some();
    let kept_before = image::batch_kept_hits();
    // per pass: the posts collected, the flush's answers and ms, and the time the posts reached the game
    type Flush = (usize, Option<(Option<Result<Vec<Value>>>, f64)>, u64);
    let mut flushes: Vec<Flush> = Vec::new();
    let mut lane_post_ms = None;
    for (k, pass) in passes.iter().enumerate() {
        if pass.is_empty() {
            flushes.push((0, None, crate::stage_settle::now_ms()));
            continue;
        }
        let ((), collected) = image::with_collect(
            || {
                for ((at, id, tool, args, joined), _) in pass {
                    let t = Instant::now();
                    let from = image::collected();
                    // the order's own post (its module sequence number and game date) is the one taken after the call
                    let _ = image::take_post_seq();
                    let out = image::without_ui(|| {
                        if wait {
                            call(tool, args)
                        } else {
                            image::with_verdict_mode(image::VerdictMode::Defer, || call(tool, args))
                        }
                    });
                    posted += 1;
                    let seq = image::take_post_seq();
                    let r = order_result(id, tool, out, ms(t));
                    waits[*at] = (r["result"] == "pending").then(|| {
                        (
                            Pending {
                                id: id.clone(),
                                tool: tool.clone(),
                                args: args.clone(),
                                generation: image::store().generation(),
                                // the game date at the post itself when the module named it (a picture's hour may
                                // be hours older than the post: judged from it, a command not yet run read as not
                                // applied)
                                hour: seq.map(|s| s.date).or(issued_hour),
                                seq,
                                posted_ms: crate::stage_settle::now_ms(),
                                joined_id: joined.clone(),
                            },
                            from..image::collected(),
                            k,
                        )
                    });
                    results[*at] = r;
                }
            },
            batching,
        );
        // the collected posts in one module request; each order's own answers decide what is final now
        let flushed = if collected.is_empty() {
            None
        } else {
            let t = Instant::now();
            let answers = flusher.map(|f| f(&collected));
            Some((answers, ms(t)))
        };
        if k == 0 {
            lane_post_ms = Some(ms(began));
        }
        // a collected post reached the game with the flush: its post time is the flush's end
        flushes.push((collected.len(), flushed, crate::stage_settle::now_ms()));
    }
    let hour_now = live_hour();
    let mut to_look: Vec<(usize, Pending)> = Vec::new();
    let mut frame_ran = false;
    for (i, (r, w)) in results.iter_mut().zip(waits).enumerate() {
        let Some((mut p, range, k)) = w else {
            hand_over_at_send(r, rid, hour_now);
            continue;
        };
        let (_, flushed, flushed_ms) = &flushes[k];
        if !range.is_empty() && flushed.is_some() {
            p.posted_ms = *flushed_ms;
        }
        r["posted_ms"] = json!(p.posted_ms);
        if let (false, Some((answers, _))) = (range.is_empty(), flushed) {
            match answers {
                Some(Ok(a)) => {
                    let mine: Vec<&Value> = a
                        .get(range.clone())
                        .map(|x| x.iter().collect())
                        .unwrap_or_default();
                    let posted_any = mine.iter().any(|x| x["posted"].as_i64().unwrap_or(0) > 0);
                    let nothing_reached = mine
                        .iter()
                        .all(|x| x["stage"] == "none" || x["result"] == "refused_by_policy");
                    // the batch's posts carry their sequence numbers: the order's newest one is what the game must
                    // have executed before its read-back may judge
                    if let Some(s) = mine
                        .iter()
                        .filter_map(|x| image::post_seq_of(x))
                        .max_by_key(|s| s.seq)
                    {
                        p.seq = Some(s);
                        p.hour = Some(s.date);
                    }
                    r["module"] = json!(mine);
                    // the module's own read-back saw an effect: the frame that ran the batch's commands has run
                    frame_ran |= mine.iter().any(|x| x["stage"] == "executed");
                    if !posted_any {
                        // nothing of this order reached the game's queue: final now, nothing to judge
                        let code = if nothing_reached {
                            "inproc_refused"
                        } else {
                            "refused_by_game_check"
                        };
                        r["result"] = json!("refused");
                        r["code"] = json!(code);
                        hand_over_at_send(r, rid, hour_now);
                        continue;
                    }
                }
                Some(Err(e)) => {
                    // the batch request failed: posted or not is unknown, so the verdict judges it
                    r["batch_error"] = json!({"code": e.code, "message": e.message});
                }
                None => {}
            }
        }
        to_look.push((i, p));
    }
    let at_once = if wait {
        for (_, p) in to_look {
            pending().put(p);
        }
        Value::Null
    } else {
        look_at_once(&mut results, to_look, frame_ran, rid, call)
    };
    let flush_ms: Vec<f64> = flushes
        .iter()
        .filter_map(|f| f.1.as_ref().map(|x| x.1))
        .collect();
    let module_batch = json!({"posts": flushes.iter().map(|f| f.0).sum::<usize>(),
        "ms": (!flush_ms.is_empty()).then(|| flush_ms.iter().sum::<f64>()),
        "reads_kept": image::batch_kept_hits() - kept_before, "at_once": at_once,
        // the orders run apart (they wait for the input controller) and when the lane's posts reached the game
        "apart": passes[1].len(), "lane_post_ms": lane_post_ms});
    // one row per batch: what went to the module in one job and how many reads the batch kept
    eprintln!(
        "[order_batch] {}",
        json!({"orders": results.len(), "posted": posted, "module_batch": module_batch, "ms": ms(began)})
    );
    Ok(
        json!({"posted": posted, "verify": if wait { "wait" } else { "next_snapshot" },
        "generation": image::store().generation(), "module_batch": module_batch,
        "ms": {"total": ms(began)}, "results": results}),
    )
}

/// Which orders of a batch run apart (after the lane's orders and their post): the ones the lane does not take,
/// and every later order of the same army, wing, fleet or state as one of them (it stays behind it, in order).
fn apart_of(orders: &[(&str, &Value)], lane: &dyn Fn(&str, &Value) -> bool) -> Vec<bool> {
    let mut held: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    orders
        .iter()
        .map(|(tool, a)| {
            let subjects = subjects_of(a);
            let apart = !lane(tool, a) || subjects.iter().any(|s| held.contains(s));
            if apart {
                held.extend(subjects);
            }
            apart
        })
        .collect()
}

/// What an order acts on, as its arguments name it: armies (army, armies, army_group, group), wings, fleets and the
/// state it acts in.
fn subjects_of(a: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for (key, kind) in [
        ("army", "army"),
        ("armies", "army"),
        ("army_group", "army"),
        ("group", "army"),
        ("wing", "wing"),
        ("wings", "wing"),
        ("fleet", "fleet"),
        ("fleets", "fleet"),
        ("state_id", "state"),
    ] {
        let v = &a[key];
        let items: Vec<&Value> = match v {
            Value::Array(l) => l.iter().collect(),
            Value::Null => Vec::new(),
            v => vec![v],
        };
        out.extend(items.into_iter().map(|x| {
            format!(
                "{kind}:{}",
                x.as_str().map_or_else(|| x.to_string(), str::to_string)
            )
        }));
    }
    out
}

/// How long the looks right after a batch's post wait for the game's next frame when no order of the batch has shown
/// its effect yet: the commands run on the game's next frame, paused or not, and the module's own read-backs that
/// succeed see the effect 5-125 ms after the request (module.c RB_BUDGET). Past it nothing is called failed: the rest
/// is judged on the next picture, as before.
const AT_ONCE_FRAME_MS: f64 = 250.0;

/// The verdicts of a batch's posted orders from targeted reads right after the post, instead of the next picture: each
/// order's own tool looks in the `Early` mode the first newer picture would use (the same read functions: a move's
/// headings and provinces, a units order's membership, a plan's own read), and a round of looks shares one read of
/// each kind (`image::with_kept_reads`). Only a reached effect is final in that mode, so a verdict here is the one the
/// picture would give; an order not seen yet is read again, and left to the picture (pending, never failed) once the
/// game's frame is known to have run (an order of the batch settled, or the module saw an effect) and one more round
/// found nothing, or after `AT_ONCE_FRAME_MS` without any frame seen, or when the game hour turned (the picture's
/// `Judge` look takes over). A settled order's result carries `judged:"at_once"` and its post-to-verdict time, and is
/// handed over in the orders section like any final answer at send.
fn look_at_once(
    results: &mut [Value],
    mut rest: Vec<(usize, Pending)>,
    mut frame_ran: bool,
    rid: &str,
    call: &dyn Fn(&str, &Value) -> Result<Value>,
) -> Value {
    if rest.is_empty() {
        return Value::Null;
    }
    let t = Instant::now();
    let looked = rest.len();
    let (mut rounds, mut settled, mut rounds_after_frame, mut skipped) =
        (0u32, 0usize, 0u32, 0usize);
    let issued = rest.iter().filter_map(|(_, p)| p.hour).min();
    // the newest module post of the orders looked at: when every one has its sequence number, the game's frame is
    // known to have run them only once the module's executed-up-to number covers it (a settled neighbour or a module
    // read-back of another order proves nothing about a command posted after it)
    let seq_max = rest
        .iter()
        .map(|(_, p)| p.seq.map(|s| s.seq))
        .collect::<Option<Vec<_>>>()
        .and_then(|v| v.into_iter().max());
    if seq_max.is_some() {
        frame_ran = false;
    }
    let mut executed = false;
    let why_stopped = loop {
        rounds += 1;
        let seen_before = frame_ran;
        let round = std::mem::take(&mut rest);
        image::with_kept_reads(|| {
            for (i, p) in round {
                let lt = Instant::now();
                let out = image::without_ui(|| {
                    image::with_look_may_skip(true, || {
                        image::with_verdict_mode(image::VerdictMode::Early, || {
                            call(&p.tool, &p.args)
                        })
                    })
                });
                if out.as_ref().is_ok_and(|v| v.get("look_skipped").is_some()) {
                    skipped += 1;
                    rest.push((i, p));
                    continue;
                }
                let r = order_result(&p.id, &p.tool, out, ms(lt));
                if r["result"] == "pending" {
                    rest.push((i, p));
                    continue;
                }
                settled += 1;
                frame_ran |= seq_max.is_none();
                let mut v = results[i].take();
                for k in ["result", "code", "message", "receipt", "stage"] {
                    match r.get(k) {
                        Some(x) if !x.is_null() => v[k] = x.clone(),
                        _ => {
                            if let Some(m) = v.as_object_mut() {
                                m.remove(k);
                            }
                        }
                    }
                }
                v["judged"] = json!("at_once");
                v["looks"] = json!(rounds);
                let now_hour = live_hour();
                stamp_verdict(
                    &mut v,
                    p.posted_ms,
                    crate::stage_settle::now_ms(),
                    p.hour.zip(now_hour).map(|(h, n)| n - h),
                );
                hand_over_at_send(&v, rid, now_hour);
                results[i] = v;
            }
        });
        if seen_before {
            rounds_after_frame += 1;
        }
        if rest.is_empty() {
            break "all_settled";
        }
        if rounds_after_frame >= 1 {
            break if executed { "executed" } else { "frame_ran" };
        }
        // the module says the game executed every post looked at: one more round reads their effect and is the last
        if let Some(m) = seq_max.filter(|_| !executed) {
            if image::post_executed(m) == Some(true) {
                executed = true;
                frame_ran = true;
                continue;
            }
        }
        if let (Some(h), Some(now)) = (issued, live_hour()) {
            if now > h {
                break "hour_turned";
            }
        }
        if ms(t) >= AT_ONCE_FRAME_MS {
            break "no_frame_seen";
        }
        // the game's next frame (it runs the posted commands) comes in milliseconds; a round of looks is itself reads
        crate::phase::sleep(std::time::Duration::from_millis(2));
    };
    let left = rest.len();
    for (_, p) in rest {
        pending().put(p);
    }
    let row = json!({"looked": looked, "settled": settled, "left_to_picture": left, "rounds": rounds,
        "seq": seq_max, "executed": executed,
        "looks_skipped": skipped, "stopped": why_stopped, "ms": ms(t)});
    eprintln!("[orders_at_once] {row}");
    row
}

/// Every order of a batch ends in one recorded outcome in the snapshot's `orders` section: an order
/// whose result was final in the batch's own answer (applied by its tool's read-back, refused by a
/// guard, the game's check or the module) is handed over there too, marked `at_send`, so a consumer
/// that reads only the section sees every outcome once. An order refused `ui_route_only` is not an
/// outcome (its sender runs it alone) and is not handed over.
fn hand_over_at_send(r: &Value, rid: &str, hour: Option<i32>) {
    let result = r["result"].as_str().unwrap_or("");
    if result == "pending"
        || r["code"] == "ui_route_only"
        || r["code"] == "invalid_arguments"
            && r["message"].as_str().is_some_and(|m| m.contains("twice"))
    {
        return;
    }
    let mut v = r.clone();
    if let Some(m) = v.as_object_mut() {
        m.remove("receipt");
        m.remove("module");
        m.insert("at_send".into(), json!(true));
        m.insert(
            "request_id".into(),
            json!(format!("{rid}:{}", r["id"].as_str().unwrap_or(""))),
        );
        m.insert(
            "judged_at".into(),
            json!({"generation": image::store().generation(), "hour": hour}),
        );
    }
    pending().deliver(v);
}

/// An order whose verdict waits for a newer image.
#[derive(Clone)]
pub struct Pending {
    pub id: String,
    pub tool: String,
    pub args: Value,
    /// The image generation and game hour when it was posted.
    pub generation: u64,
    pub hour: Option<i32>,
    /// When it reached the game (unix ms; a batch's collected post: the end of its flush).
    pub posted_ms: u64,
    /// The batch's request id joined with the order's id, as the sender reads it back in the verdict (the tool itself
    /// may have run under its bounded form, `tool_request_id`).
    pub joined_id: String,
    /// The module's sequence number of the order's newest post: its read-back judges only once the game executed it.
    pub seq: Option<image::PostSeq>,
}

/// The look a pending order gets on a picture of game hour `hour`, posted at `post_hour`, given whether the game has
/// executed its post (`executed`: the module's executed-up-to number against the post's; None: not known). Pure.
/// - not executed: only a reached target is final (Early), whatever the hours: an unchanged read proves nothing
///   before the game ran the command; two game hours after the post it is the last look, named `not_executed`.
/// - executed: any settled outcome is final at once (Judge), the last look two hours after the post (Final).
/// - not known (no module sequence): the hour rule (Judge one hour after the post, Final two).
fn look_mode(
    post_hour: Option<i32>,
    hour: i32,
    executed: Option<bool>,
) -> (image::VerdictMode, Option<&'static str>) {
    let last = post_hour.is_some_and(|h| hour >= h + 2);
    match executed {
        Some(false) if last => (image::VerdictMode::Final, Some("not_executed_by_game_time")),
        Some(false) => (image::VerdictMode::Early, Some("not_executed")),
        _ if last => (image::VerdictMode::Final, None),
        Some(true) => (image::VerdictMode::Judge, None),
        None if post_hour.is_some_and(|h| hour > h) => (image::VerdictMode::Judge, None),
        None => (image::VerdictMode::Early, None),
    }
}

/// Whether post `seq` is in the picture: from the executed-up-to number known before its copy began (`in_picture`)
/// when known, else from the module asked now (`now`; None when it cannot be asked). Pure but for `now`.
fn executed_in(
    seq: i64,
    in_picture: Option<i64>,
    now: impl FnOnce() -> Option<i64>,
) -> Option<bool> {
    match in_picture {
        Some(e) => Some(e >= seq),
        None => now().map(|e| e >= seq),
    }
}

/// The orders posted by hoi4_orders whose verdict is not in yet, and the verdicts not yet delivered.
#[derive(Default)]
pub struct PendingTable {
    inner: std::sync::Mutex<(Vec<Pending>, Vec<Value>)>,
}
impl PendingTable {
    /// Drop every pending order and undelivered verdict (after a save load their objects are gone).
    pub fn clear(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.0.clear();
        g.1.clear();
        deferred().lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
    fn put(&self, p: Pending) {
        if let Some(s) = p.seq {
            image::want_exec_seq(s.seq);
        }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.0.retain(|q| q.id != p.id || q.joined_id != p.joined_id);
        if g.0.len() < 4096 {
            g.0.push(p);
        }
    }
    fn take_due(&self, generation: u64) -> Vec<Pending> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let (due, keep): (Vec<_>, Vec<_>) = g.0.drain(..).partition(|p| generation > p.generation);
        g.0 = keep;
        due
    }
    fn back(&self, p: Pending) {
        self.put(p);
    }
    fn deliver(&self, v: Value) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.1.push(v);
        let n = g.1.len();
        if n > 4096 {
            g.1.drain(..n - 4096);
        }
    }
    fn has_delivered(&self) -> bool {
        !self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .is_empty()
    }
    fn delivered(&self) -> Vec<Value> {
        std::mem::take(&mut self.inner.lock().unwrap_or_else(|e| e.into_inner()).1)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn len(&self) -> usize {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).0.len()
    }
}
pub fn pending() -> &'static PendingTable {
    static T: std::sync::OnceLock<PendingTable> = std::sync::OnceLock::new();
    T.get_or_init(PendingTable::default)
}

/// The verdicts of pending orders on an image newer than their post (CONTRACT v2 item 4): each is
/// looked at once per newer image with its own tool and request id (a read; nothing is sent again);
/// a look two game hours after the post is the last ("never_ran" when still unknown). Returns the
/// verdicts settled now plus any not yet delivered, and how many still wait.
/// A verdict slower than this is named in an `[orders_slow]` row.
const SLOW_VERDICT_MS: f64 = 50.0;
/// A look skipped for a held input controller past this many game hours from its order is counted apart (the orders
/// section's `looks_skipped_late`). It still never waits: a look that waited for an input order's UI run held a war
/// bed's picture 7.7 s (q81, hoi4_army_plan behind hoi4_general_trait's 9 s run); the next picture looks again.
const LOOK_SKIP_HOURS: i32 = 24;
/// Looks skipped for a held input controller (the orders section's count).
static SKIPPED_LOOKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SKIPPED_LATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn skipped_looks() -> u64 {
    SKIPPED_LOOKS.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn judge_pending(
    generation: u64,
    hour: i32,
    call: &dyn Fn(&str, &Value) -> Result<Value>,
) -> Value {
    judge_pending_for(generation, hour, call, true)
}

/// Pictures without the orders section that found verdicts waiting and left them for the requester that asks for
/// them (a verdict is never handed to a requester that did not ask: `verdicts_to_non_owner` stays 0).
static HELD_FOR_OWNER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TO_NON_OWNER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The orders whose last look was skipped for a held input controller: (tool, game hour of the first skip) by
/// joined request id. The orders section lists them as `deferred_looks`, a sign that the order is being looked at
/// and its verdict follows once the controller is free.
fn deferred() -> &'static std::sync::Mutex<std::collections::BTreeMap<String, (String, i32)>> {
    static D: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<String, (String, i32)>>,
    > = std::sync::OnceLock::new();
    D.get_or_init(Default::default)
}

/// `judge_pending` for one picture: `owner` when the requester asked for the orders section (it alone takes the
/// verdicts).
pub fn judge_pending_for(
    generation: u64,
    hour: i32,
    call: &dyn Fn(&str, &Value) -> Result<Value>,
    owner: bool,
) -> Value {
    let table = pending();
    // the module's executed-up-to number, read once per picture and only when an order waits on it
    let exec_now: std::cell::OnceCell<Option<i64>> = std::cell::OnceCell::new();
    // how far the game had executed before this picture's copy began: a post executed later is not in it
    let in_picture = image::store().exec_seq_of(generation);
    for p in table.take_due(generation) {
        let executed = p.seq.and_then(|s| {
            executed_in(s.seq, in_picture, || {
                *exec_now.get_or_init(image::exec_seq_now)
            })
        });
        let (mode, held) = look_mode(p.hour, hour, executed);
        let last = mode == image::VerdictMode::Final;
        if let Some(why) = held {
            eprintln!(
                "[orders_not_executed] {}",
                json!({"id": p.joined_id, "tool": p.tool, "seq": p.seq.map(|s| s.seq),
                    "post_hour": p.hour, "hour": hour, "exec_seq": exec_now.get().copied().flatten(), "look": why})
            );
        }
        let t = Instant::now();
        // a look finding the input controller held by an input order's UI run is skipped (looked at again on the
        // next picture), never waited for
        let out = image::without_ui(|| {
            image::with_look_may_skip(true, || {
                image::with_verdict_mode(mode, || call(&p.tool, &p.args))
            })
        });
        let took = ms(t);
        let skipped = out.as_ref().is_ok_and(|v| v.get("look_skipped").is_some());
        if !skipped {
            deferred()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&p.joined_id);
        }
        if skipped {
            SKIPPED_LOOKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if p.hour.is_some_and(|h| hour >= h + LOOK_SKIP_HOURS) {
                SKIPPED_LATE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            deferred()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(p.joined_id.clone())
                .or_insert((p.tool.clone(), hour));
            table.back(Pending {
                generation,
                hour: p.hour.or(Some(hour)),
                ..p
            });
            continue;
        }
        // the orders section's stalls (a picture's orders part up to seconds): each verdict is its tool's own settle
        // look, run in the picture; a slow one is named with its tool and look
        if took > SLOW_VERDICT_MS {
            eprintln!(
                "[orders_slow] {}",
                json!({"hour": hour, "tool": p.tool, "mode": format!("{mode:?}"), "ms": took,
                    "waiting": table.len()})
            );
        }
        let mut r = order_result(&p.id, &p.tool, out, took);
        if r["result"] == "pending" && !last {
            let hour = p.hour.or(Some(hour)); // posted before any image: counted from its first look
            table.back(Pending {
                generation,
                hour,
                ..p
            });
            continue;
        }
        if r["code"] == "action_unconfirmed" {
            r["result"] = json!("never_ran");
        }
        r["request_id"] = json!(p.joined_id);
        r["judged_at"] = json!({"generation": generation, "hour": hour});
        stamp_verdict(
            &mut r,
            p.posted_ms,
            crate::stage_settle::now_ms(),
            p.hour.map(|h| hour - h),
        );
        table.deliver(r);
    }
    let verdicts = if owner {
        table.delivered()
    } else {
        if table.has_delivered() {
            HELD_FOR_OWNER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Vec::new()
    };
    let deferred_looks: Vec<Value> = deferred()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|(id, (tool, since))| json!({"request_id": id, "tool": tool, "since_hour": since}))
        .collect();
    let relaxed = std::sync::atomic::Ordering::Relaxed;
    json!({"verdicts": verdicts, "waiting": table.len(), "looks_skipped": skipped_looks(),
        "looks_skipped_late": SKIPPED_LATE.load(relaxed), "deferred_looks": deferred_looks,
        "verdicts_held_for_owner": HELD_FOR_OWNER.load(relaxed), "verdicts_to_non_owner": TO_NON_OWNER.load(relaxed)})
}

/// A verdict's post-to-verdict time (`posted_ms`, `post_to_verdict_ms`, game hours from the post) and its
/// `[order_verdict]` row (one per verdict: the tool, the result and the wall time from the post to the look that
/// judged it).
fn stamp_verdict(r: &mut Value, posted_ms: u64, now_ms: u64, hours: Option<i32>) {
    let took = now_ms.saturating_sub(posted_ms);
    r["posted_ms"] = json!(posted_ms);
    r["post_to_verdict_ms"] = json!(took);
    r["post_to_verdict_hours"] = json!(hours);
    eprintln!(
        "[order_verdict] {}",
        json!({"tool": r["tool"], "result": r["result"], "post_to_verdict_ms": took, "hours": hours})
    );
}

/// The request id an order's tool runs under: the batch's id joined with the order's (`run:hour:id`) when it is a valid
/// tool request id (at most 96 bytes of letters, digits and `-_.:`), else a bounded form that is the same for the same
/// joined id (its valid head and a hash of the whole), so a long or unusual id never refuses the order. The verdicts
/// and the handed-over results carry the joined id itself. Pure.
pub fn tool_request_id(joined: &str) -> String {
    let valid = |b: u8| b.is_ascii_alphanumeric() || b"-_.:".contains(&b);
    if !joined.is_empty() && joined.len() <= 96 && joined.bytes().all(valid) {
        return joined.to_string();
    }
    // FNV-1a over the whole id, twice with different offsets: 128 bits, stable across runs and builds
    let fnv = |offset: u64| {
        joined.bytes().fold(offset, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        })
    };
    let head: String = joined
        .bytes()
        .take_while(|b| valid(*b))
        .take(56)
        .map(char::from)
        .collect();
    format!(
        "{head}~{:016x}{:016x}",
        fnv(0xcbf2_9ce4_8422_2325),
        fnv(0x6c62_272e_07bb_0142)
    )
    .replace('~', "-h")
}

/// One order's result from its tool's receipt. Pure.
pub fn order_result(id: &str, tool: &str, out: Result<Value>, ms: f64) -> Value {
    match out {
        Ok(v) => {
            let status = v
                .get("status")
                .or_else(|| v.get("receipt").and_then(|r| r.get("status")))
                .or_else(|| v.get("result").and_then(|r| r.get("status")))
                .and_then(Value::as_str)
                .unwrap_or("");
            let result = match status {
                "Verified" => "applied",
                "Diverged" => "diverged",
                "NotApplied" => "refused",
                "Unconfirmed" => "never_ran",
                "Unknown" | "Pending" | "Posted" | "" => "pending",
                _ => "pending",
            };
            let mut r = json!({"id": id, "tool": tool, "result": result, "stage": v.get("stage").cloned().unwrap_or(Value::Null), "ms": ms, "receipt": v});
            if result == "refused" {
                r["code"] = json!("action_not_applied");
            }
            r
        }
        Err(e) => {
            json!({"id": id, "tool": tool, "result": "refused", "code": e.code, "message": e.message, "ms": ms})
        }
    }
}

/// The lockstep addendum (after `load_save`): everything the runtime holds that names an object address is stale:
/// the image, its ranges and sections (with their counters), pending orders and their verdicts, the signals'
/// baselines (the sections they compare) and the divisions section's trend memory. Scan and code facts are kept.
pub fn forget_after_load() {
    image::store().forget_all();
    pending().clear();
    crate::division_section::forget();
}

/// `hoi4_step` (TESTS ONLY; CONTRACT.md "lockstep test clock"): post the orders as hoi4_orders does without waiting,
/// advance `hours` game hours through the module's accel op (one main-thread job per request, repeated while its
/// budget cut it short), then answer the snapshot of that hour. `gate` checks the session (testing, RUN/lockstep.json,
/// paused); `snap` answers hoi4_snapshot for the given arguments.
pub fn step(
    args: &Map<String, Value>,
    gate: &dyn Fn() -> Result<()>,
    call: &dyn Fn(&str, &Value) -> Result<Value>,
    snap: &dyn Fn(&Map<String, Value>) -> Result<Value>,
) -> Result<Value> {
    for k in args.keys() {
        if ![
            "orders",
            "hours",
            "sections",
            "since",
            "args",
            "after_load",
            "lease_token",
            "request_id",
        ]
        .contains(&k.as_str())
        {
            return Err(Error::new(
                "invalid_arguments",
                format!("hoi4_step takes orders, hours, sections, since, args, after_load, lease_token, request_id; not {k}"),
            ));
        }
    }
    let hours = args.get("hours").and_then(Value::as_i64).unwrap_or(1);
    if !(1..=744).contains(&hours) {
        return Err(Error::new("invalid_arguments", "hours: 1 to 744"));
    }
    gate()?;
    let stepper = image::stepper().ok_or_else(|| {
        Error::new(
            "not_lockstep",
            "no lockstep route on this platform (the in-process module's accel op)",
        )
    })?;
    let began = Instant::now();
    if args.get("after_load") == Some(&json!(true)) {
        forget_after_load();
    }
    // 1. the orders, posted without waiting (their verdicts come in the snapshot's orders section)
    let t = Instant::now();
    let orders = match args.get("orders").and_then(Value::as_array) {
        Some(list) if !list.is_empty() => {
            let mut o = Map::new();
            o.insert("orders".into(), json!(list));
            o.insert("verify".into(), json!("next_snapshot"));
            for k in ["lease_token", "request_id"] {
                if let Some(v) = args.get(k) {
                    o.insert(k.into(), v.clone());
                }
            }
            orders(&o, call)?
        }
        _ => json!({"posted": 0, "results": []}),
    };
    let post_ms = ms(t);
    // 2. the hours: one module job each, the remainder again while the job's budget cut it short
    let t = Instant::now();
    let mut left = hours;
    let mut run = 0i64;
    let mut first = true;
    let mut module = Value::Null;
    while left > 0 {
        let reply = stepper(&json!({"hours": left, "budget_ms": 2000, "drain": 1, "capture": 0}))?;
        let did = reply["hours_run"].as_i64().unwrap_or(0);
        if reply["result"]
            .as_str()
            .is_some_and(|r| r != "ok" && r != "done")
            && did == 0
        {
            let why = reply["reason"].as_str().unwrap_or("refused").to_string();
            let code = if why.contains("smoothing") {
                "smoothing_on"
            } else if why.contains("paused") {
                "not_paused"
            } else {
                "step_refused"
            };
            return Err(Error::new(
                code,
                format!("the module did not advance: {why}"),
            ));
        }
        if did <= 0 && !first {
            break;
        }
        first = false;
        run += did;
        left -= did.max(0);
        module = reply;
        if did <= 0 {
            break;
        }
    }
    let step_ms = ms(t);
    // 3. the snapshot of the hour reached (a fresh image: the game stands paused, so it is of that hour)
    image::store().invalidate();
    let t = Instant::now();
    let mut sa = Map::new();
    for k in ["sections", "since", "args"] {
        if let Some(v) = args.get(k) {
            sa.insert(k.into(), v.clone());
        }
    }
    sa.insert("max_age_ms".into(), json!(0));
    let snapshot = snap(&sa)?;
    Ok(json!({
        "hour": snapshot["date_raw"], "hours_run": run, "hours_asked": hours, "lockstep": true,
        "orders": orders, "snapshot": snapshot,
        "ms": {"post": post_ms, "step": step_ms, "snapshot": ms(t), "total": ms(began)},
        "module": module,
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_batch_syncs_its_journal_once_per_module_write_and_at_its_end_not_per_receipt() {
        use super::{defer_sync, sync_deferred, with_group_sync, GROUP_SYNC};
        let path = std::env::temp_dir().join(format!("group-sync-{}.jsonl", std::process::id()));
        let f = std::fs::File::create(&path).unwrap();
        let pending = || GROUP_SYNC.with(|g| g.borrow().as_ref().map(Vec::len));
        assert!(
            !defer_sync(1, &f).unwrap(),
            "outside a batch a record syncs at once"
        );
        let ((), synced) = with_group_sync(|| {
            assert!(defer_sync(1, &f).unwrap());
            assert!(defer_sync(1, &f).unwrap());
            assert_eq!(
                pending(),
                Some(1),
                "one journal file is synced once for many records"
            );
            // the module channel syncs before a write: nothing of the batch reaches the game before its receipts
            sync_deferred().unwrap();
            assert_eq!(pending(), Some(0));
            assert!(
                defer_sync(1, &f).unwrap(),
                "records after the write wait for the batch's end"
            );
        });
        synced.unwrap();
        assert_eq!(pending(), None, "the group ends with the batch");
        assert!(!defer_sync(1, &f).unwrap());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_long_joined_request_id_runs_its_tool_under_a_bounded_one_and_keeps_its_own_in_the_verdict()
    {
        use super::tool_request_id;
        assert_eq!(tool_request_id("r:b"), "r:b", "a valid id is kept as it is");
        let long = format!(
            "{}:1939.9.3.14:{}",
            "run-".repeat(12),
            "air_mission_".repeat(5)
        );
        assert!(long.len() > 96);
        let t = tool_request_id(&long);
        assert!(
            t.len() <= 96
                && t.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),
            "{t}"
        );
        assert_eq!(
            t,
            tool_request_id(&long),
            "the same id each time (idempotent retries)"
        );
        assert_ne!(
            t,
            tool_request_id(&format!("{long}x")),
            "two orders never share one"
        );
        let odd = tool_request_id("run:hour:a b/c");
        assert!(odd.starts_with("run:hour:a-h") && odd.len() <= 96, "{odd}");
        // through hoi4_orders: the tool sees the bounded id, the verdict and the at-send result the joined one
        let _one = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        super::pending().clear();
        let seen = std::cell::RefCell::new(Vec::new());
        let call = |_: &str, a: &serde_json::Value| -> crate::error::Result<serde_json::Value> {
            seen.borrow_mut()
                .push(a["request_id"].as_str().unwrap_or("").to_string());
            Ok(serde_json::json!({"status": "Posted"}))
        };
        let rid = "q".repeat(60);
        let oid = "o".repeat(50);
        let args: serde_json::Map<String, serde_json::Value> = serde_json::from_value(
            serde_json::json!({"lease_token": "l", "request_id": rid, "orders": [{"id": oid, "tool": "hoi4_research_start", "args": {}}]}),
        )
        .unwrap();
        super::orders(&args, &call).unwrap();
        let sent = seen.borrow()[0].clone();
        assert!(sent.len() <= 96 && sent.contains("-h"), "{sent}");
        let gen = crate::image::store().generation() + 1;
        let v = super::judge_pending(gen, i32::MAX, &|_, _| {
            Ok(serde_json::json!({"status": "Verified"}))
        });
        let mine: Vec<_> = v["verdicts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["id"] == oid.as_str())
            .collect();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0]["request_id"], format!("{rid}:{oid}"));
        super::pending().clear();
    }

    #[test]
    fn a_verdict_carries_its_post_time_and_the_wall_time_to_it() {
        let mut r = serde_json::json!({"tool": "hoi4_army_detach", "result": "applied"});
        super::stamp_verdict(&mut r, 1_000, 1_250, Some(2));
        assert_eq!(r["posted_ms"], 1_000);
        assert_eq!(r["post_to_verdict_ms"], 250);
        assert_eq!(r["post_to_verdict_hours"], 2);
        // a clock set back never gives a negative time
        super::stamp_verdict(&mut r, 2_000, 1_000, None);
        assert_eq!(r["post_to_verdict_ms"], 0);
    }

    /// A war bed (1.20.2): the picture's armies and divisions reads were made again by tool calls of the same game hour.
    /// One read is shared in its hour while nothing is written; a new hour or a write reads again.
    #[test]
    fn the_session_type_is_kept_from_a_hello_or_an_armies_answer() {
        // before any module read: unknown (the core then cannot assume it owns the clock)
        note_session(&json!({"ok": true}));
        note_session(&json!({"session": {"type": "host", "server": "14CNetworkServer"}}));
        assert_eq!(session(), "host");
        note_session(&json!({"session": "single_player"}));
        assert_eq!(session(), "single_player");
        // a value the module never states is not kept
        note_session(&json!({"session": "sideways"}));
        assert_eq!(session(), "single_player");
    }

    #[test]
    fn a_read_is_shared_within_its_hour_until_a_write() {
        let k = key("hoi4_armies", &json!({"threat": false, "t": "share-test"}));
        let e = image::write_epoch();
        shared_put(k.clone(), 7001, e, &json!({"armies": 3}));
        assert_eq!(shared_get(&k, 7001, e), Some(json!({"armies": 3})));
        assert_eq!(
            shared_get(&k, 7002, e),
            None,
            "another game hour reads again"
        );
        assert_eq!(
            shared_get(&k, 7001, e + 1),
            None,
            "a write in between reads again"
        );
        assert!(SHARED_READS.contains(&"hoi4_armies") && SHARED_READS.contains(&"hoi4_supply"));
        assert!(
            !SHARED_READS.contains(&"hoi4_army_offensive"),
            "orders are never shared"
        );
    }

    /// the tests that post into or drain the one pending table run one at a time
    static PENDING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    #[test]
    fn a_step_checks_its_arguments_and_its_gate_before_anything_moves() {
        let call =
            |_: &str, _: &Value| -> Result<Value> { panic!("nothing is posted before the gate") };
        let snap =
            |_: &Map<String, Value>| -> Result<Value> { panic!("no snapshot before the gate") };
        let ok_gate = || -> Result<()> { Ok(()) };
        let args = |v: Value| v.as_object().cloned().unwrap();
        let e = step(&args(json!({"hours": 0})), &ok_gate, &call, &snap).unwrap_err();
        assert_eq!(e.code, "invalid_arguments");
        let e = step(
            &args(json!({"hours": 1, "speed": 5})),
            &ok_gate,
            &call,
            &snap,
        )
        .unwrap_err();
        assert_eq!(e.code, "invalid_arguments");
        let gate = || -> Result<()> { Err(Error::new("not_paused", "runs")) };
        let e = step(&args(json!({"hours": 1})), &gate, &call, &snap).unwrap_err();
        assert_eq!(e.code, "not_paused");
    }

    use super::*;

    #[test]
    fn every_section_tool_is_an_image_read() {
        for (_, tool, raw) in SECTIONS {
            assert!(is_image_read(tool), "{tool}");
            assert!(serde_json::from_str::<Value>(raw).is_ok());
        }
    }

    #[test]
    fn a_batch_refuses_ui_only_kinds_and_maps_receipts() {
        let _one = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let args: Map<String, Value> =
            serde_json::from_value(json!({"lease_token":"l","request_id":"r",
            "orders":[{"id":"a","tool":"hoi4_design_create","args":{}},
                      {"id":"b","tool":"hoi4_army_move","args":{"army":"X","province_id":5}},
                      {"id":"b","tool":"hoi4_army_move","args":{}},
                      {"id":"c","tool":"hoi4_army_move","args":{"army":"Y"}}]}))
            .unwrap();
        let calls = std::cell::RefCell::new(Vec::new());
        let call = |t: &str, a: &Value| -> Result<Value> {
            assert!(image::no_ui());
            assert!(image::refuse_ui().is_err());
            calls.borrow_mut().push((t.to_string(), a.clone()));
            if a["army"] == "Y" {
                return Err(Error::new("army_unknown", "no army Y"));
            }
            Ok(json!({"status":"Verified","stage":"verified"}))
        };
        let out = orders(&args, &call).unwrap();
        let r = out["results"].as_array().unwrap();
        assert_eq!(r[0]["code"], "ui_route_only");
        assert_eq!(r[1]["result"], "applied");
        assert_eq!(r[2]["code"], "invalid_arguments");
        assert_eq!(r[3]["code"], "army_unknown");
        assert_eq!(calls.borrow()[0].1["request_id"], "r:b");
        assert_eq!(out["posted"], 2);
        assert!(!image::no_ui());
    }

    #[test]
    fn an_order_final_in_the_batch_answer_is_handed_over_once_in_the_orders_section() {
        let _one = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let args: Map<String, Value> =
            serde_json::from_value(json!({"lease_token":"l","request_id":"hs",
            "orders":[{"id":"a","tool":"hoi4_design_create","args":{}},
                      {"id":"b","tool":"hoi4_army_commander","args":{"army":"X","general":"G"}},
                      {"id":"c","tool":"hoi4_army_commander","args":{"army":"Y","general":"G"}}]}))
            .unwrap();
        let call = |_: &str, a: &Value| -> Result<Value> {
            if a["army"] == "Y" {
                return Err(Error::new("unknown_commander", "no such general"));
            }
            Ok(json!({"status":"Verified"}))
        };
        orders(&args, &call).unwrap();
        let g = image::store().generation();
        let mine = |v: &Value| -> Vec<Value> {
            v["verdicts"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|x| {
                    x["request_id"]
                        .as_str()
                        .is_some_and(|r| r.starts_with("hs:"))
                })
                .cloned()
                .collect()
        };
        let got = mine(&judge_pending(g, 1, &|_, _| unreachable!()));
        assert_eq!(
            got.len(),
            2,
            "applied and refused, not the ui_route_only one: {got:?}"
        );
        assert!(got.iter().all(|v| v["at_send"] == true));
        assert!(got
            .iter()
            .any(|v| v["id"] == "b" && v["result"] == "applied"));
        assert!(got.iter().any(|v| v["id"] == "c"
            && v["result"] == "refused"
            && v["code"] == "unknown_commander"));
        assert!(
            mine(&judge_pending(g, 1, &|_, _| unreachable!())).is_empty(),
            "handed over once"
        );
    }

    #[test]
    fn a_look_skipped_for_a_held_controller_is_looked_at_again_and_never_waits() {
        let _one = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let args: Map<String, Value> =
            serde_json::from_value(json!({"lease_token":"l","request_id":"sk",
            "orders":[{"id":"m1","tool":"hoi4_army_detach","args":{"army":"X","divisions":["d"]}}]}))
            .unwrap();
        let post =
            |_: &str, _: &Value| -> Result<Value> { Ok(json!({"receipt":{"status":"Posted"}})) };
        orders(&args, &post).unwrap();
        let g = image::store().generation();
        let mine = |v: &Value| {
            v["verdicts"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| v["request_id"] == "sk:m1")
                .count()
        };
        let skip = |_: &str, _: &Value| -> Result<Value> {
            if image::look_may_skip() {
                Ok(json!({"status":"Posted","look_skipped":"held"}))
            } else {
                Ok(json!({"receipt":{"status":"Verified"}}))
            }
        };
        // first look at hour 10 (its counted hour), then the last-look hour passes while the controller is held
        let before = skipped_looks();
        assert_eq!(mine(&judge_pending(g + 1, 10, &skip)), 0);
        assert_eq!(
            mine(&judge_pending(g + 2, 13, &skip)),
            0,
            "a skipped last look is not closed"
        );
        assert!(skipped_looks() >= before + 2);
        // a day after its first look the look still never waits: skipped, counted late
        let late = SKIPPED_LATE.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(mine(&judge_pending(g + 3, 10 + LOOK_SKIP_HOURS, &skip)), 0);
        assert!(SKIPPED_LATE.load(std::sync::atomic::Ordering::Relaxed) > late);
        // the controller let go: the next picture's look settles it
        let free =
            |_: &str, _: &Value| -> Result<Value> { Ok(json!({"receipt":{"status":"Verified"}})) };
        assert_eq!(mine(&judge_pending(g + 4, 11 + LOOK_SKIP_HOURS, &free)), 1);
    }

    #[test]
    fn a_verdict_goes_only_to_the_requester_that_asks_for_orders_exactly_once() {
        let _one = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let args: Map<String, Value> =
            serde_json::from_value(json!({"lease_token":"l","request_id":"ow",
            "orders":[{"id":"m1","tool":"hoi4_army_detach","args":{"army":"X","divisions":["d"]}},
                      {"id":"m2","tool":"hoi4_army_detach","args":{"army":"Y","divisions":["e"]}}]}))
            .unwrap();
        let post =
            |_: &str, _: &Value| -> Result<Value> { Ok(json!({"receipt":{"status":"Posted"}})) };
        orders(&args, &post).unwrap();
        let g = image::store().generation();
        let mine = |v: &Value| {
            v["verdicts"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| {
                    v["request_id"]
                        .as_str()
                        .is_some_and(|r| r.starts_with("ow:"))
                })
                .count()
        };
        let skip_m2 = |_: &str, a: &Value| -> Result<Value> {
            if a["army"] == "Y" && image::look_may_skip() {
                Ok(json!({"status":"Posted","look_skipped":"held"}))
            } else {
                Ok(json!({"receipt":{"status":"Verified"}}))
            }
        };
        // a picture of another requester (no orders section) looks first: it judges m1 but hands nothing over,
        // and m2's skipped look is listed as deferred
        let other = judge_pending_for(g + 1, 20, &skip_m2, false);
        assert_eq!(
            mine(&other),
            0,
            "a requester that did not ask takes no verdict"
        );
        assert!(other["deferred_looks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["request_id"] == "ow:m2"));
        assert_eq!(other["verdicts_to_non_owner"], 0);
        // the owner's picture, interleaved: it gets m1 once; m2 still deferred
        let owner = judge_pending_for(g + 2, 21, &skip_m2, true);
        assert_eq!(mine(&owner), 1);
        assert!(owner["deferred_looks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["request_id"] == "ow:m2"));
        // another non-owner picture with the controller free judges m2 and keeps it for the owner
        let free =
            |_: &str, _: &Value| -> Result<Value> { Ok(json!({"receipt":{"status":"Verified"}})) };
        let other2 = judge_pending_for(g + 3, 22, &free, false);
        assert_eq!(mine(&other2), 0);
        assert!(other2["verdicts_held_for_owner"].as_u64().unwrap() >= 1);
        assert!(!other2["deferred_looks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["request_id"] == "ow:m2"));
        let owner2 = judge_pending_for(g + 4, 23, &free, true);
        assert_eq!(mine(&owner2), 1, "m2 reaches the owner");
        assert_eq!(
            mine(&judge_pending_for(g + 5, 24, &free, true)),
            0,
            "each verdict once"
        );
    }

    #[test]
    fn a_batch_answers_at_once_and_the_verdict_comes_with_a_newer_image() {
        let _one = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let args: Map<String, Value> =
            serde_json::from_value(json!({"lease_token":"l","request_id":"pv",
            "orders":[{"id":"m1","tool":"hoi4_army_move","args":{"army":"X","province_id":5}}]}))
            .unwrap();
        // posted in Defer; the looks right after the post (Early) do not see it yet: left to the picture
        let post = |_: &str, _: &Value| -> Result<Value> {
            assert!(matches!(
                image::verdict_mode(),
                image::VerdictMode::Defer | image::VerdictMode::Early
            ));
            Ok(json!({"receipt":{"status":"Posted"}}))
        };
        let out = orders(&args, &post).unwrap();
        assert_eq!(out["results"][0]["result"], "pending");
        assert_eq!(out["module_batch"]["at_once"]["left_to_picture"], 1);
        assert_eq!(out["verify"], "next_snapshot");
        let g = image::store().generation();
        // the same generation: not looked at yet
        let none = judge_pending(g, 100, &|_, _| unreachable!());
        assert!(none["verdicts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["request_id"] != "pv:m1"));
        // a newer image of the same hour: one look, still pending
        let early = judge_pending(g + 1, 100, &|_, a| {
            assert_eq!(a["request_id"], "pv:m1");
            assert!(matches!(
                image::verdict_mode(),
                image::VerdictMode::Early | image::VerdictMode::Judge
            ));
            Ok(json!({"receipt":{"status":"Posted"}}))
        });
        assert!(early["verdicts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["request_id"] != "pv:m1"));
        // two hours on: the last look; a verified receipt is delivered once
        let done = judge_pending(g + 2, 1_000_000, &|_, _| {
            Ok(json!({"receipt":{"status":"Verified"}}))
        });
        let v: Vec<&Value> = done["verdicts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["request_id"] == "pv:m1")
            .collect();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0]["result"], "applied");
        let again = judge_pending(g + 3, 1_000_001, &|_, _| unreachable!());
        assert!(again["verdicts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["request_id"] != "pv:m1"));
    }

    #[test]
    fn a_batch_order_seen_by_the_read_right_after_its_post_is_verified_at_once_and_the_rest_waits_for_the_picture(
    ) {
        let _one = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let args: Map<String, Value> =
            serde_json::from_value(json!({"lease_token":"l","request_id":"ao",
            "orders":[{"id":"m1","tool":"hoi4_army_move","args":{"army":"X","province_id":5}},
                      {"id":"m2","tool":"hoi4_army_assign","args":{"state":"Y"}},
                      {"id":"m3","tool":"hoi4_army_move","args":{"army":"Z","province_id":6}}]}))
            .unwrap();
        let looks = std::cell::Cell::new(0u32);
        // m1 shows its effect on the second look (the game's frame ran between), m2 on the first, m3 never: the
        // verdict is the Early look's (only a reached effect is final), the same the first newer picture gives
        let call = |_: &str, a: &Value| -> Result<Value> {
            let id = a["request_id"].as_str().unwrap_or("");
            match image::verdict_mode() {
                image::VerdictMode::Defer => Ok(json!({"receipt":{"status":"Posted"}})),
                image::VerdictMode::Early => {
                    looks.set(looks.get() + 1);
                    let seen = id == "ao:m2" || (id == "ao:m1" && looks.get() > 3);
                    Ok(json!({"receipt":{"status": if seen { "Verified" } else { "Posted" }}}))
                }
                m => panic!("no look in {m:?} right after the post"),
            }
        };
        let out = orders(&args, &call).unwrap();
        let r = |i: usize| out["results"][i].clone();
        assert_eq!(r(0)["result"], "applied", "{out}");
        assert_eq!(r(0)["judged"], "at_once");
        assert!(r(0)["post_to_verdict_ms"].is_u64());
        assert_eq!(r(1)["result"], "applied");
        assert_eq!(
            r(2)["result"],
            "pending",
            "never seen: left to the picture, not failed"
        );
        let row = &out["module_batch"]["at_once"];
        assert_eq!(row["settled"], 2);
        assert_eq!(row["left_to_picture"], 1);
        assert_eq!(row["stopped"], "frame_ran", "{row}");
        assert_eq!(
            row["rounds"], 2,
            "one round after the frame was seen, no more"
        );
        // the settled ones are handed over once in the orders section; the rest is judged on a newer image
        let g = image::store().generation();
        let section = judge_pending(g + 1, 100, &|_, a| {
            assert_eq!(a["request_id"], "ao:m3");
            Ok(json!({"receipt":{"status":"Verified"}}))
        });
        let mine: Vec<&Value> = section["verdicts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| {
                v["request_id"]
                    .as_str()
                    .is_some_and(|x| x.starts_with("ao:"))
            })
            .collect();
        assert_eq!(mine.len(), 3, "{section}");
        assert!(mine.iter().filter(|v| v["at_send"] == true).count() == 2);
    }

    /// A post the game executed after the picture's copy began is not in the picture: judged by what was executed
    /// before the copy (the bench: a move executed 3 ms after the copy began read unchanged and closed NotApplied, at
    /// speeds 3 and 4, 4 and 5 orders a run); the module asked now only when the picture does not know.
    #[test]
    fn a_post_executed_after_the_copy_began_is_not_judged_on_that_picture() {
        let asked = std::cell::Cell::new(0);
        let now = || {
            asked.set(asked.get() + 1);
            Some(10)
        };
        assert_eq!(
            executed_in(7, Some(6), now),
            Some(false),
            "executed by now, not before the copy: not in the picture"
        );
        assert_eq!(executed_in(7, Some(7), now), Some(true));
        assert_eq!(asked.get(), 0, "the picture knew: the module is not asked");
        assert_eq!(
            executed_in(7, None, now),
            Some(true),
            "unknown to the picture: the module asked now"
        );
        assert_eq!(executed_in(7, None, || None), None);
        // the image notes it: a capture with a waited post past what answers said asks how far the game executed
        image::want_exec_seq(3);
        assert_eq!(
            look_mode(Some(100), 101, executed_in(7, Some(6), || Some(10))).0,
            image::VerdictMode::Early
        );
    }

    #[test]
    fn a_post_the_game_has_not_executed_is_looked_at_only_for_its_effect_whatever_the_picture_hour()
    {
        use image::VerdictMode::{Early, Final, Judge};
        // bench e464045e: a picture an hour older than the post judged it at once (heading_elsewhere, slots null)
        assert_eq!(
            look_mode(Some(100), 101, Some(false)),
            (Early, Some("not_executed"))
        );
        assert_eq!(
            look_mode(Some(100), 100, Some(true)),
            (Judge, None),
            "executed: settled at once"
        );
        assert_eq!(
            look_mode(Some(100), 102, Some(false)),
            (Final, Some("not_executed_by_game_time")),
            "two game hours without the game running it: the last look, named"
        );
        assert_eq!(look_mode(Some(100), 102, Some(true)), (Final, None));
        // no module sequence: the hour rule as before
        assert_eq!(look_mode(Some(100), 100, None), (Early, None));
        assert_eq!(look_mode(Some(100), 101, None), (Judge, None));
        assert_eq!(look_mode(None, 101, None), (Early, None));
        let reply = json!({"posted":1,"seq":7,"seq_date":4242,"exec_seq":6});
        assert_eq!(
            image::post_seq_of(&reply),
            Some(image::PostSeq { seq: 7, date: 4242 })
        );
        assert_eq!(image::post_seq_of(&json!({"posted":0})), None);
    }

    #[test]
    fn a_pending_order_is_judged_only_once_the_module_says_the_game_executed_its_post() {
        let _one = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        image::set_exec_probe(image::test_exec_probe);
        let mk = |id: &str, seq: i64| Pending {
            id: id.into(),
            tool: "hoi4_research_start".into(),
            args: json!({"request_id": format!("nx:{id}")}),
            generation: 0,
            hour: Some(100),
            posted_ms: 0,
            joined_id: format!("nx:{id}"),
            seq: Some(image::PostSeq { seq, date: 100 }),
        };
        pending().put(mk("later", 1_000_000));
        pending().put(mk("ran", 3));
        let seen = std::cell::RefCell::new(Vec::new());
        let call = |_: &str, a: &Value| -> Result<Value> {
            seen.borrow_mut().push((
                a["request_id"].as_str().unwrap_or("").to_string(),
                image::verdict_mode(),
            ));
            Ok(json!({"receipt":{"status":"Posted"}}))
        };
        let g = image::store().generation();
        judge_pending(g + 1, 100, &call);
        let mode = |id: &str| {
            seen.borrow()
                .iter()
                .rev()
                .find(|(r, _)| r == id)
                .map(|x| x.1)
        };
        assert_eq!(
            mode("nx:later"),
            Some(image::VerdictMode::Early),
            "posted, not executed: no unchanged verdict"
        );
        assert_eq!(
            mode("nx:ran"),
            Some(image::VerdictMode::Judge),
            "executed in the post's own hour: judged now"
        );
        let out = judge_pending(g + 2, 102, &call);
        assert_eq!(
            mode("nx:later"),
            Some(image::VerdictMode::Final),
            "the game-time time-out is the last look"
        );
        let nx = || {
            seen.borrow()
                .iter()
                .filter(|x| x.0.starts_with("nx:"))
                .count()
        };
        let looked = nx();
        judge_pending(g + 3, 103, &call);
        assert_eq!(nx(), looked, "nothing stays posted forever: {out}");
    }

    #[test]
    fn a_held_counter_omits_the_body() {
        let since: Map<String, Value> = serde_json::from_value(json!({"wars": 3})).unwrap();
        assert_eq!(
            section_value(3, Some(&since), "wars", &json!({"x":1}), 7)["body"],
            Value::Null
        );
        assert_eq!(
            section_value(4, Some(&since), "wars", &json!({"x":1}), 7)["changed"],
            true
        );
    }

    #[test]
    fn receipts_map_to_results() {
        assert_eq!(
            order_result("a", "t", Ok(json!({"status":"Diverged"})), 1.0)["result"],
            "diverged"
        );
        assert_eq!(
            order_result("a", "t", Ok(json!({"status":"NotApplied"})), 1.0)["result"],
            "refused"
        );
        assert_eq!(
            order_result("a", "t", Ok(json!({})), 1.0)["result"],
            "pending"
        );
    }

    #[test]
    fn the_alerts_section_is_read_again_every_game_hour() {
        // same hour, same input: kept; the next hour: read again whatever the fingerprint says
        assert!(keep_allowed("alerts", 100, 100));
        assert!(!keep_allowed("alerts", 100, 101));
        // an image section keeps across hours on its fingerprint; a channel section never keeps
        assert!(keep_allowed("country", 100, 101));
        assert!(!keep_allowed("wars", 100, 100));
    }

    #[test]
    fn the_timing_row_names_each_section_with_its_time_and_how_it_was_answered() {
        let mut sec = Map::new();
        sec.insert("armies".into(), json!(12.3456));
        sec.insert("country".into(), json!(0.0123));
        let mut how = Map::new();
        how.insert("country".into(), json!("kept"));
        let row = timing_row(
            7,
            20.0,
            1.5,
            &sec,
            &how,
            json!({"hoi4_supply": {"calls": 1, "memo": 0, "ms": 3.0}}),
        );
        assert_eq!(row["hour"], json!(7));
        assert_eq!(
            row["sections"]["armies"],
            json!({"ms": 12.35, "how": "ran"})
        );
        assert_eq!(
            row["sections"]["country"],
            json!({"ms": 0.01, "how": "kept"})
        );
        assert_eq!(row["between"]["hoi4_supply"]["calls"], json!(1));
    }

    #[test]
    fn reads_between_snapshots_are_counted_and_cleared() {
        let _g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        let _ = take_between();
        note_between("hoi4_x_test", 2.0, false);
        note_between("hoi4_x_test", 0.0, true);
        let b = take_between();
        assert_eq!(b["hoi4_x_test"], json!({"calls": 2, "memo": 1, "ms": 2.0}));
        assert!(take_between().get("hoi4_x_test").is_none());
    }

    /// A flat live memory for the image reads below.
    struct Flat;
    impl crate::memory::ReadMemory for Flat {
        fn read(&self, _: u64, n: usize) -> Result<Vec<u8>> {
            Ok(vec![1; n])
        }
    }
    impl Process for Flat {
        fn check(&self) -> Result<()> {
            Ok(())
        }
        fn image_base(&self) -> u64 {
            0
        }
    }

    #[test]
    fn a_section_whose_reader_went_around_the_image_is_never_kept_on_its_trace() {
        // recorded war bed: the battles, country, research and stockpile sections ran once and were kept on 785
        // pictures (the macOS adapter reads its own live process, the trace held nothing that moved)
        let img = Arc::new(image::Image::from_chunks(
            1,
            100,
            vec![(0x1000, vec![7; 64])],
        ));
        SNAP.with(|s| *s.borrow_mut() = Some(img));
        let through = read(&Flat, "hoi4_x_section", &json!({}), &|p| {
            p.read(0x1008, 8)?;
            Ok(json!({}))
        });
        assert!(through.is_ok());
        let t = TRACE
            .with(|c| c.borrow_mut().take())
            .and_then(image::Trace::into_reads);
        assert_eq!(
            t,
            Some(vec![(0x1008, 8)]),
            "a read through the image is its input"
        );
        let around = read(&Flat, "hoi4_x_section", &json!({}), &|p| {
            p.read(0x1008, 8)?;
            image::note_bypass();
            Ok(json!({}))
        });
        assert!(around.is_ok());
        assert!(
            TRACE.with(|c| c.borrow_mut().take()).is_none(),
            "a read around the image proves nothing"
        );
        SNAP.with(|s| *s.borrow_mut() = None);
    }

    #[test]
    fn the_supply_section_is_read_every_three_game_hours() {
        assert!(cadence_keeps("supply", 100, 100));
        assert!(cadence_keeps("supply", 100, 102));
        assert!(
            !cadence_keeps("supply", 100, 103),
            "three hours old: read again"
        );
        assert!(
            !cadence_keeps("supply", 100, 99),
            "a kept body from a later hour (a load) is read again"
        );
        assert!(
            !cadence_keeps("battles", 100, 100),
            "only cadenced sections"
        );
    }

    #[test]
    fn once_a_game_day_each_section_states_its_age_and_whether_it_was_held() {
        let mut how = Map::new();
        how.insert("battles".into(), json!("kept"));
        how.insert("armies".into(), json!("ran"));
        let ran_at: BTreeMap<String, i32> =
            [("battles".to_string(), 100), ("armies".to_string(), 172)]
                .into_iter()
                .collect();
        // battles confirmed by its input bytes (of this image), armies read live an hour after the image
        let fact: BTreeMap<String, i32> =
            [("battles".to_string(), 172), ("armies".to_string(), 173)]
                .into_iter()
                .collect();
        let row = section_ages(172, &how, &ran_at, &fact, &Map::new());
        assert_eq!(
            row["sections"]["battles"],
            json!({"how": "kept", "age_hours": 72, "fact_age_hours": 0})
        );
        assert_eq!(
            row["sections"]["armies"],
            json!({"how": "ran", "age_hours": 0, "fact_age_hours": -1})
        );
        assert_eq!(row["held"], json!(["battles"]));
        assert_eq!(row["spread_hours"], json!(1));
        assert_eq!(row["day"], json!(7));
        assert!(day_turned(24 * 9_000));
        assert!(!day_turned(24 * 9_000 + 5), "one row a game day");
        assert!(day_turned(24 * 9_001));
    }

    #[test]
    fn a_section_that_errors_states_its_error_text_in_the_daily_row() {
        let mut how = Map::new();
        how.insert("research".into(), json!("error"));
        how.insert("armies".into(), json!("ran"));
        let mut answers = Map::new();
        answers.insert(
            "research".into(),
            json!({"counter": 0, "body": null, "error": {"code": "not_available",
            "cause": "invalid_type", "message": "Expected one of A, found B"}}),
        );
        answers.insert("armies".into(), json!({"counter": 3, "body": {}}));
        let row = section_ages(48, &how, &BTreeMap::new(), &BTreeMap::new(), &answers);
        assert_eq!(
            row["sections"]["research"]["error"]["cause"],
            json!("invalid_type")
        );
        assert_eq!(
            row["sections"]["research"]["error"]["message"],
            json!("Expected one of A, found B")
        );
        assert!(row["sections"]["armies"].get("error").is_none());
        // an error row without an answer still says so
        let row = section_ages(48, &how, &BTreeMap::new(), &BTreeMap::new(), &Map::new());
        assert_eq!(
            row["sections"]["research"]["error"]["code"],
            json!("unknown")
        );
    }

    #[test]
    fn a_section_sized_to_the_game_reads_every_page_and_says_when_it_is_still_cut() {
        // three pages of two lines; the reader answers by offset
        let call = |_: &str, a: &Value| -> Result<Value> {
            let off = a["offset"].as_u64().unwrap_or(0);
            let next = if off + 2 < 6 {
                json!(off + 2)
            } else {
                Value::Null
            };
            Ok(
                json!({"total_count": 6, "page_count": 2, "next_offset": next,
                "lines": [off, off + 1], "unsupported": []}),
            )
        };
        let (body, pages) =
            all_pages(&call, "hoi4_production_lines", &json!({"limit": 2})).unwrap();
        assert_eq!(pages, 3);
        assert_eq!(body["lines"], json!([0, 1, 2, 3, 4, 5]));
        assert_eq!(body["page_count"], json!(6));
        assert!(body["next_offset"].is_null());
        assert_eq!(truncation(&body), None);
        // a collection longer than the page bound stays marked
        let endless = |_: &str, a: &Value| -> Result<Value> {
            Ok(
                json!({"total_count": 9999, "next_offset": a["offset"].as_u64().unwrap_or(0) + 1, "lines": [1]}),
            )
        };
        let (body, pages) = all_pages(&endless, "hoi4_production_lines", &json!({})).unwrap();
        assert_eq!(pages, MAX_PAGES);
        assert_eq!(truncation(&body).unwrap()["total"], json!(9999));
        // battles: fewer shown than fought
        assert_eq!(
            truncation(&json!({"battles": 230, "shown": 200})),
            Some(json!({"shown": 200, "total": 230}))
        );
        assert_eq!(truncation(&json!({"battles": 12, "shown": 12})), None);
        assert_eq!(game_size("battles"), Some((r#"{"limit":200}"#, false)));
        assert_eq!(game_size("armies"), None);
        assert_eq!(store_key("battles", true), "battles@game");
        assert_eq!(store_key("battles", false), "battles");
        assert!(truncated_today("production", 24 * 500));
        assert!(!truncated_today("production", 24 * 500 + 3));
    }

    #[test]
    fn a_body_kept_on_its_cadence_is_dated_when_its_reader_ran_and_a_confirmed_one_by_the_image() {
        assert_eq!(kept_fact_hour(true, 100, 102), 100);
        assert_eq!(kept_fact_hour(false, 100, 102), 102);
        let fact: BTreeMap<String, i32> = [("supply".to_string(), 100)].into_iter().collect();
        let v = section_value(
            5,
            None,
            "supply",
            &json!({"x": 1}),
            kept_fact_hour(true, 100, 102),
        );
        assert_eq!(v["hour"], json!(100));
        assert_eq!(fact_spread(102, &fact), 2);
        assert_eq!(fact_spread(102, &BTreeMap::new()), 0);
    }

    #[test]
    fn the_sections_read_beside_the_bundle_take_no_module_part_and_a_panicked_reader_is_an_error() {
        for n in BESIDE_BUNDLE {
            assert!(SECTIONS.iter().any(|s| s.0 == *n), "{n} is a section");
            assert!(
                !CHANNEL_SECTIONS.contains(n) && !matches!(*n, "armies" | "wars" | "divisions"),
                "{n}"
            );
        }
        let out = SectionOut::panicked("air", 7);
        assert_eq!(
            (out.how, out.value["error"]["cause"].clone()),
            (Some("error"), json!("reader_panicked"))
        );
        assert_eq!(out.value["hour"], json!(7));
    }

    #[test]
    fn a_channel_section_is_kept_on_its_token_for_a_bounded_number_of_hours() {
        let k = SectionKept {
            counter: 3,
            body_hash: 9,
            body: json!({"armies": []}),
            input: Some((Vec::new(), 77)),
            generation: 1,
            hour: 100,
        };
        assert!(channel_keeps(&k, Some(77), 100));
        assert!(channel_keeps(&k, Some(77), 100 + CHANNEL_KEEP_HOURS - 1));
        assert!(
            !channel_keeps(&k, Some(77), 100 + CHANNEL_KEEP_HOURS),
            "read again at the bound"
        );
        assert!(
            !channel_keeps(&k, Some(78), 101),
            "another token: the rows changed"
        );
        assert!(!channel_keeps(&k, None, 101), "no token: the reader runs");
        assert!(
            !channel_keeps(&k, Some(77), 99),
            "an older hour (a load) never answers"
        );
        let traced = SectionKept {
            input: Some((vec![(0x10, 8)], 77)),
            ..k.clone()
        };
        assert!(
            !channel_keeps(&traced, Some(77), 100),
            "a fingerprint of reads is not a token"
        );
    }

    #[test]
    fn the_consistency_row_counts_every_fact_the_token_missed() {
        let k = SectionKept {
            counter: 3,
            body_hash: 9,
            body: json!({"armies": [{"name": "A", "planning": {"mean": 0.2}}], "unassigned": []}),
            input: Some((Vec::new(), 77)),
            generation: 1,
            hour: 100,
        };
        let same = consistency_row("armies", 106, &k, &k.body.clone());
        assert_eq!(
            (same["differences"].clone(), same["fault"].clone()),
            (json!(0), json!(false))
        );
        let fresh = json!({"armies": [{"name": "A", "planning": {"mean": 0.3}}], "unassigned": ["x"], "new": 1});
        let row = consistency_row("armies", 106, &k, &fresh);
        assert_eq!(row["differences"], json!(3));
        assert_eq!(row["kept_hours"], json!(6));
        assert_eq!(row["fault"], json!(true));
        assert_eq!(
            row["paths"],
            json!(["/armies/0/planning/mean", "/new", "/unassigned"])
        );
    }

    #[test]
    fn two_reads_of_an_unchanged_game_hash_equal_whatever_their_read_times() {
        let a = json!({"wars": [{"enemy": "X", "states": [1, 2]}], "seen_at": "1 May, 10:00",
            "freshness": {"elapsed_ms": 12.5, "parts_ms": {"seen": 3.0}}, "ms": 40.1, "age_hours": 2});
        let b = json!({"wars": [{"enemy": "X", "states": [1, 2]}], "seen_at": "1 May, 11:00",
            "freshness": {"elapsed_ms": 97.0, "parts_ms": {"seen": 70.2}}, "ms": 5.0, "age_hours": 3});
        assert_eq!(section_hash(&a), section_hash(&b));
        let c = json!({"wars": [{"enemy": "X", "states": [1, 3]}], "seen_at": "1 May, 10:00"});
        assert_ne!(
            section_hash(&a),
            section_hash(&c),
            "a fact that moved is a change"
        );
        assert_eq!(
            json_differences(&a, &b).0,
            0,
            "the consistency row ignores stamps too"
        );
    }
}
