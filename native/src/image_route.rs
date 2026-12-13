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
    "hoi4_designs",
    "hoi4_template_get",
    "hoi4_division_templates",
    "hoi4_pockets",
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
    if !HARMLESS.contains(&name) && !is_image_read(name) {
        image::store().invalidate();
    }
}

fn stamp(p: &dyn Process) -> Result<i32> {
    crate::game::date_raw(p)
}

thread_local! {
    /// The image a hoi4_snapshot runs its sections on, with the current section's trace.
    static SNAP: RefCell<Option<Arc<image::Image>>> = const { RefCell::new(None) };
    static TRACE: RefCell<Option<image::Trace>> = const { RefCell::new(None) };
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
    if !in_snapshot {
        if let Some(v) = image::store().memo_get(&k, img.generation) {
            return Ok(v);
        }
    }
    let p = ImageProcess::new(&img, live);
    let p = if in_snapshot { p.traced() } else { p };
    let out = image::with_image_mark(|| call(&p));
    if in_snapshot {
        let t = p.take_trace();
        TRACE.with(|c| *c.borrow_mut() = t);
    }
    match out {
        Ok(v) => {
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

/// Sections whose readers also ask the module's channel (their inputs are not all in the image, so
/// an unchanged fingerprint does not prove an unchanged body): always run.
const CHANNEL_SECTIONS: &[&str] = &["wars", "fleets", "mios", "armies"];

fn ms(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 10000.0).round() / 10.0
}

/// `hoi4_snapshot` (contract section 1). `clock` is the server's own overview (date, speed, paused);
/// `call` runs one read tool through the server (visibility rule included).
pub fn snapshot(
    live: &dyn Process,
    args: &Map<String, Value>,
    clock: &dyn Fn() -> Result<Value>,
    call: &dyn Fn(&str, &Value) -> Result<Value>,
) -> Result<Value> {
    for k in args.keys() {
        if ![
            "sections",
            "since",
            "max_age_ms",
            "args",
            "same_hour",
            "view",
        ]
        .contains(&k.as_str())
        {
            return Err(Error::new(
                "invalid_arguments",
                format!(
                    "hoi4_snapshot takes sections, since, max_age_ms, args, same_hour, view; not {k}"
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
                if s != "clock" && !SECTIONS.iter().any(|t| t.0 == s) {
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
    let mut sections = Map::new();
    let mut sec_ms = Map::new();
    for &name in &wanted {
        if name == "clock" {
            let kept = image::store().section("clock");
            let h = image::body_hash(&clock_body);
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
                },
            );
            sections.insert(
                "clock".into(),
                section_value(counter, since, "clock", &clock_body, img.date_raw),
            );
            continue;
        }
        let (_, tool, raw) = SECTIONS.iter().find(|s| s.0 == name).copied().unwrap();
        let mut a: Value = serde_json::from_str(raw).unwrap_or_else(|_| json!({}));
        if let Some(Value::Object(extra)) = args.get("args").and_then(|x| x.get(name)) {
            for (k, v) in extra {
                a[k] = v.clone();
            }
        }
        let st = Instant::now();
        let kept = image::store().section(name).filter(|k| k.body_hash != 0);
        // unchanged input bytes (same arguments): the reader is not run at all
        let skip = kept.as_ref().is_some_and(|k| {
            !CHANNEL_SECTIONS.contains(&name)
                && k.input
                    .as_ref()
                    .is_some_and(|(reads, fp)| image::fingerprint(&img, reads) == Some(*fp))
                && args.get("args").and_then(|x| x.get(name)).is_none()
        });
        if skip {
            let k = kept.unwrap();
            sections.insert(
                name.into(),
                section_value(k.counter, since, name, &k.body, img.date_raw),
            );
            sec_ms.insert(name.into(), json!(ms(st)));
            continue;
        }
        SNAP.with(|s| *s.borrow_mut() = Some(img.clone()));
        TRACE.with(|c| *c.borrow_mut() = None);
        let got = call(tool, &a);
        SNAP.with(|s| *s.borrow_mut() = None);
        let trace = TRACE.with(|c| c.borrow_mut().take());
        // a channel section is read live by the module (its own main-thread job): its hour is the live
        // hour right after; an image section's hour is the image's
        let hour = if CHANNEL_SECTIONS.contains(&name) {
            stamp(live).unwrap_or(img.date_raw)
        } else {
            img.date_raw
        };
        sec_ms.insert(name.into(), json!(ms(st)));
        match got {
            Ok(body) => {
                let h = image::body_hash(&body);
                let counter = match &kept {
                    Some(k) if k.body_hash == h => k.counter,
                    Some(k) => k.counter + 1,
                    None => 1,
                };
                let input = trace
                    .and_then(image::Trace::into_reads)
                    .and_then(|reads| image::fingerprint(&img, &reads).map(|fp| (reads, fp)));
                image::store().put_section(
                    name,
                    SectionKept {
                        counter,
                        body_hash: h,
                        body: body.clone(),
                        input,
                        generation: img.generation,
                    },
                );
                sections.insert(
                    name.into(),
                    section_value(counter, since, name, &body, hour),
                );
            }
            Err(e) => {
                let counter = kept.as_ref().map_or(0, |k| k.counter);
                let code = if is_structural(&e) || e.code == "torn_read" {
                    "torn_read"
                } else {
                    "not_available"
                };
                sections.insert(
                    name.into(),
                    json!({"counter": counter, "changed": false, "body": null, "hour": hour,
                        "error": {"code": code, "cause": e.code, "message": e.message}}),
                );
            }
        }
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
        "ms": {"total": ms(began), "capture": capture_ms, "sections": sec_ms},
        "sections": sections,
    }))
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
    "hoi4_railway_build",
    "hoi4_fleet_mission",
    "hoi4_fleet_region",
    "hoi4_mio_trait",
    "hoi4_special_project_assign",
];

/// `hoi4_orders` (contract section 2). `call` runs one order tool through the server (guards included);
/// it runs with every input refused (crate::image::without_ui), so a path that would click is refused
/// `ui_route_only` instead.
pub fn orders(
    args: &Map<String, Value>,
    call: &dyn Fn(&str, &Value) -> Result<Value>,
) -> Result<Value> {
    for k in args.keys() {
        if !["orders", "verify_ms", "lease_token", "request_id"].contains(&k.as_str()) {
            return Err(Error::new(
                "invalid_arguments",
                format!("hoi4_orders takes orders, verify_ms, lease_token, request_id; not {k}"),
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
    let began = Instant::now();
    let mut results = Vec::with_capacity(list.len());
    let mut posted = 0;
    let mut seen = std::collections::HashSet::new();
    for (i, o) in list.iter().enumerate() {
        let id = o
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("o{}", i + 1));
        let tool = o.get("tool").and_then(Value::as_str).unwrap_or_default();
        let t = Instant::now();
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
        a.insert("request_id".into(), json!(format!("{rid}:{id}")));
        if ["hoi4_air_mission", "hoi4_air_hold", "hoi4_air_attach"].contains(&tool) {
            a.entry("no_mouse").or_insert(json!(true));
        }
        let out = image::without_ui(|| call(tool, &Value::Object(a)));
        posted += 1;
        results.push(order_result(&id, tool, out, ms(t)));
    }
    Ok(json!({"posted": posted, "ms": {"total": ms(began)}, "results": results}))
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
                "Unknown" | "Pending" | "" => "pending",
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

#[cfg(test)]
mod tests {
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
}
