//! THE UNITS LANE'S INPUT RECORDER: every decided hour's complete input (the picture's sections
//! and extra reads, the guard and joiner rows from memory, the plan, the verdicts of its last
//! orders) and its output (orders, records), delta-coded: a section or extra read is written only
//! when its body changed since the last line, the plan only when it changed. A war recorded so
//! replays hour by hour through the real lane (`replay::run_hours`), the enemy reader included.
//!
//! Switched on only by `HOI4_UNITS_RECORD=<directory>`; in a campaign plan (FAIR or META) it
//! stays off unless `HOI4_UNITS_RECORD_CAMPAIGN=1` also says so (a stream records nothing by
//! default). Bounds: `HOI4_UNITS_RECORD_MB` (default 400) per run, and the measured write time per
//! hour; past the size bound one closing line says so and nothing more is written. Each segment of
//! 32 MB is compressed with the system's gzip when it is closed (`hours-NNN.jsonl.gz`); the open
//! segment stays plain. The recording holds private game state: it stays in the run directory,
//! never in Git.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::exec_core;

const SEGMENT_BYTES: u64 = 32 << 20;

/// One run's recorder: what was last written (for the deltas) and the bounds.
pub struct Recorder {
    dir: PathBuf,
    segment: u32,
    file: Option<std::fs::File>,
    seg_bytes: u64,
    total_bytes: u64,
    cap_bytes: u64,
    closed: bool,
    sections: BTreeMap<String, u64>,
    extra: BTreeMap<String, u64>,
    plan: u64,
    pub ms_total: f64,
    pub hours: u64,
}

fn digest(v: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.to_string().hash(&mut h);
    h.finish()
}

fn result_json(r: &exec_core::Result_) -> Value {
    match r {
        exec_core::Result_::Applied => json!("applied"),
        exec_core::Result_::Pending => json!("pending"),
        exec_core::Result_::Refused(c) => json!({"refused": c}),
        exec_core::Result_::Diverged(c) => json!({"diverged": c}),
        exec_core::Result_::Deferred(c) => json!({"deferred": c}),
    }
}

/// Whether a run records: the switch names a directory, and a campaign plan also switches it on.
pub fn wanted(dir: Option<&str>, campaign_ok: Option<&str>, plan: &Value) -> Option<PathBuf> {
    let dir = dir.map(str::trim).filter(|d| !d.is_empty())?;
    let (kind, _) = crate::session_mode::of_plan(Some(plan));
    if matches!(kind, crate::session_mode::Kind::Campaign) && campaign_ok != Some("1") {
        return None;
    }
    Some(PathBuf::from(dir))
}

impl Recorder {
    pub fn new(dir: &Path, cap_mb: u64) -> Recorder {
        Recorder {
            dir: dir.to_path_buf(),
            segment: 0,
            file: None,
            seg_bytes: 0,
            total_bytes: 0,
            cap_bytes: cap_mb << 20,
            closed: false,
            sections: BTreeMap::new(),
            extra: BTreeMap::new(),
            plan: 0,
            ms_total: 0.0,
            hours: 0,
        }
    }

    fn path(&self, seg: u32) -> PathBuf {
        self.dir.join(format!("hours-{seg:03}.jsonl"))
    }

    /// The line of one decided hour (pure: the deltas against what was last written).
    pub fn line(
        &mut self,
        pic: &exec_core::Picture,
        guards: &BTreeSet<String>,
        joiners: &BTreeSet<String>,
        plan: &Value,
        outcomes: &[exec_core::Outcome],
        d: &exec_core::Decision,
    ) -> Value {
        let mut s = serde_json::Map::new();
        for (name, sec) in &pic.sections {
            let body = match &sec.error {
                Some(e) => json!({"error": e}),
                None => json!({"body": sec.body.as_ref()}),
            };
            let h = digest(&body);
            if self.sections.insert(name.clone(), h) != Some(h) {
                s.insert(name.clone(), body);
            }
        }
        let mut x = serde_json::Map::new();
        for (k, b) in &pic.extra {
            let h = digest(b);
            if self.extra.insert(k.clone(), h) != Some(h) {
                x.insert(k.clone(), b.as_ref().clone());
            }
        }
        let gone: Vec<String> = self
            .extra
            .keys()
            .filter(|k| !pic.extra.contains_key(*k))
            .cloned()
            .collect();
        for k in &gone {
            self.extra.remove(k);
        }
        let gone_s: Vec<String> = self
            .sections
            .keys()
            .filter(|k| !pic.sections.contains_key(*k))
            .cloned()
            .collect();
        for k in &gone_s {
            self.sections.remove(k);
        }
        let ph = digest(plan);
        let plan_row = if ph != self.plan {
            self.plan = ph;
            plan.clone()
        } else {
            Value::Null
        };
        // every section's read hour and counter each line (small); a body only when it changed
        let sh: BTreeMap<&String, (i64, u64)> = pic
            .sections
            .iter()
            .map(|(k, x)| (k, (x.hour, x.counter)))
            .collect();
        json!({"h": pic.hour, "gen": pic.generation, "changed": pic.changed, "s": s, "sh": sh, "s_gone": gone_s, "x": x, "x_gone": gone,
            "guards": guards, "joiners": joiners, "plan": plan_row,
            "outcomes": outcomes.iter().map(|o| json!({"id": o.id, "tool": o.tool, "hour": o.hour, "result": result_json(&o.result)})).collect::<Vec<_>>(),
            "orders": d.orders.iter().map(|o| json!({"id": o.id, "tool": o.tool, "args": o.args, "objects": o.objects, "cause": o.cause})).collect::<Vec<_>>(),
            "records": d.records})
    }

    /// Write one hour (bounded); returns the bytes written.
    pub fn write(&mut self, line: &Value) -> u64 {
        if self.closed {
            return 0;
        }
        let mut text = line.to_string();
        text.push('\n');
        let n = text.len() as u64;
        if self.total_bytes + n > self.cap_bytes {
            self.closed = true;
            let stop = format!(
                "{}\n",
                json!({"stop": "size_bound", "bytes": self.total_bytes, "cap": self.cap_bytes, "hours": self.hours})
            );
            if let Some(f) = self.file.as_mut() {
                let _ = f.write_all(stop.as_bytes());
            }
            return 0;
        }
        if self.file.is_none() || self.seg_bytes + n > SEGMENT_BYTES {
            self.roll();
        }
        let Some(f) = self.file.as_mut() else {
            return 0;
        };
        if f.write_all(text.as_bytes()).is_err() {
            self.closed = true;
            return 0;
        }
        self.seg_bytes += n;
        self.total_bytes += n;
        self.hours += 1;
        n
    }

    /// Close the open segment (compressed in the background) and open the next one.
    fn roll(&mut self) {
        if self.file.take().is_some() {
            let done = self.path(self.segment);
            let _ = std::process::Command::new("gzip")
                .arg("-9")
                .arg(&done)
                .stdin(std::process::Stdio::null())
                .spawn();
            self.segment += 1;
            // the deltas start again in every segment: each is replayable on its own
            self.sections.clear();
            self.extra.clear();
            self.plan = 0;
        }
        let _ = std::fs::create_dir_all(&self.dir);
        self.file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path(self.segment))
            .ok();
        self.seg_bytes = 0;
        if self.file.is_none() {
            self.closed = true;
        }
    }
}

static RECORDER: Mutex<Option<Option<Recorder>>> = Mutex::new(None);

/// The lane's hook: record one decided hour when the run records (decided on the first hour).
pub fn hour(
    pic: &exec_core::Picture,
    guards: &BTreeSet<String>,
    joiners: &BTreeSet<String>,
    plan: &Value,
    outcomes: &[exec_core::Outcome],
    d: &exec_core::Decision,
) {
    let Ok(mut slot) = RECORDER.lock() else {
        return;
    };
    let rec = slot.get_or_insert_with(|| {
        wanted(
            std::env::var("HOI4_UNITS_RECORD").ok().as_deref(),
            std::env::var("HOI4_UNITS_RECORD_CAMPAIGN").ok().as_deref(),
            plan,
        )
        .map(|dir| {
            let cap = std::env::var("HOI4_UNITS_RECORD_MB")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(400);
            Recorder::new(&dir, cap)
        })
    });
    let Some(r) = rec.as_mut() else { return };
    let t0 = std::time::Instant::now();
    let line = r.line(pic, guards, joiners, plan, outcomes, d);
    r.write(&line);
    r.ms_total += t0.elapsed().as_secs_f64() * 1000.0;
}

/// The pictures, plans, guard rows and live outcomes of a recording, hour by hour (the deltas
/// applied). Reads plain and gzip segments in order.
pub struct Hour {
    pub pic: exec_core::Picture,
    pub guards: BTreeSet<String>,
    pub joiners: BTreeSet<String>,
    pub plan: Value,
    pub outcomes: Vec<Value>,
    pub orders: Vec<Value>,
}

/// Every segment's text in order (gzip segments through the system's gzip).
pub fn read_dir(dir: &Path) -> Vec<String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("hours-"))
        })
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|p| {
            if p.extension().and_then(|e| e.to_str()) == Some("gz") {
                std::process::Command::new("gzip")
                    .arg("-dc")
                    .arg(p)
                    .output()
                    .ok()
                    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            } else {
                std::fs::read_to_string(p).ok()
            }
        })
        .collect()
}

/// The recorded hours of one segment's text, the deltas applied.
pub fn hours(text: &str) -> Vec<Hour> {
    let mut sections: BTreeMap<String, exec_core::Section> = BTreeMap::new();
    let mut extra: BTreeMap<String, std::sync::Arc<Value>> = BTreeMap::new();
    let mut plan = Value::Null;
    let mut out = Vec::new();
    for l in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else {
            continue;
        };
        let Some(h) = v["h"].as_i64() else { continue };
        for (k, b) in v["s"].as_object().into_iter().flatten() {
            sections.insert(
                k.clone(),
                exec_core::Section {
                    counter: 0,
                    body: std::sync::Arc::new(b["body"].clone()),
                    hour: h,
                    error: b["error"].as_str().map(String::from),
                },
            );
        }
        for k in v["s_gone"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            sections.remove(k);
        }
        for (k, hc) in v["sh"].as_object().into_iter().flatten() {
            if let Some(x) = sections.get_mut(k) {
                x.hour = hc[0].as_i64().unwrap_or(h);
                x.counter = hc[1].as_u64().unwrap_or(0);
            }
        }
        for (k, b) in v["x"].as_object().into_iter().flatten() {
            extra.insert(k.clone(), std::sync::Arc::new(b.clone()));
        }
        for k in v["x_gone"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            extra.remove(k);
        }
        if !v["plan"].is_null() {
            plan = v["plan"].clone();
        }
        let set = |k: &str| {
            v[k].as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect::<BTreeSet<_>>()
        };
        let pic = exec_core::Picture {
            hour: h,
            generation: v["gen"].as_u64().unwrap_or(0),
            sections: sections.clone(),
            changed: set("changed"),
            extra: extra.clone(),
            ..Default::default()
        };
        out.push(Hour {
            pic,
            guards: set("guards"),
            joiners: set("joiners"),
            plan: plan.clone(),
            outcomes: v["outcomes"].as_array().cloned().unwrap_or_default(),
            orders: v["orders"].as_array().cloned().unwrap_or_default(),
        });
    }
    out
}
