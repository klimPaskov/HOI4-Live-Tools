//! The start probe's report: every read of the start and input path (crate::gui::macos::start_probe), compared with
//! the in-process module's witness when a module serves the session, as one `[start_probe] {json}` line per step on
//! stderr and RUN/start_probe.jsonl. Written when the in-game binding fails (at start, in menu mode when the reason
//! changes), after any start with HOI4_START_PROBE=1, and by `--start-probe SESSION [RUN_DIRECTORY]`.
use crate::{gui::macos::start_probe, memory::Reader, platform::Process};
use serde_json::{json, Value};
use std::path::Path;

/// The probe's records (the last one the summary). Read-only; the module's witness is asked once, bounded by its
/// own one-second main-thread wait.
pub fn records(process: &dyn Process, why: &str) -> Vec<Value> {
    let base = process.image_base();
    let r = Reader::new(process);
    let mut p = start_probe::run(&r, base);
    let witness = super::inproc::Channel::connect_checked()
        .and_then(|mut ch| ch.call_raw(start_probe::witness_request(&p.found)));
    match witness {
        Ok(w) if w["ok"].as_bool() == Some(true) => start_probe::compare(&mut p, base, &w),
        Ok(w) => p.steps.push(json!({"step": "module witness", "ok": Value::Null, "skipped": w["error"].clone()})),
        Err(e) => p.steps.push(json!({"step": "module witness", "ok": Value::Null, "skipped": format!("{} ({})", e.message, e.code)})),
    }
    let mut out = Vec::with_capacity(p.steps.len() + 2);
    out.push(json!({"step": "start", "why": why, "image_base": format!("0x{base:x}"), "build": crate::builds::READER_BUILD}));
    let summary = start_probe::summary(&p);
    out.extend(p.steps);
    out.push(summary);
    out
}

/// Print the records on stderr (one line each) and keep them in RUN/start_probe.jsonl (replaced each time).
pub fn report(process: &dyn Process, directory: Option<&Path>, why: &str) -> Vec<Value> {
    let lines = records(process, why);
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    for l in &lines {
        eprintln!("[start_probe] {l}");
    }
    if let Some(d) = directory {
        let _ = std::fs::write(d.join("start_probe.jsonl"), text);
    }
    lines
}

/// Whether HOI4_START_PROBE asks for the probe after every start (success too).
pub fn wanted() -> bool {
    std::env::var("HOI4_START_PROBE").is_ok_and(|v| v == "1")
}
