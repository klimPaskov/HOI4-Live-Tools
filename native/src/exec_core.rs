//! The executor core (draft 0 of CONTRACT.md "executor core interface"):
//! one immutable picture per game hour in, every lane decides, one batch out, verified from the
//! next picture. Driven by the hour signal (a new clock counter), never by a wall timer; no lane
//! calls a tool.
//!
//! This file holds the types other seats build against (the unit-control and operation layers in
//! `exec_units` / `exec_ops`, the combat model) and the picture builder. The order invariants are
//! in [`crate::exec_rules`], the slot and pool owners in [`crate::exec_pool`]. Today's scheduler in
//! `plan_run` moves onto these one lane at a time.

use crate::error::Result;
use crate::plan_run::{GameHour, Tools};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// A section of the picture: the body of one read tool at its default arguments (CONTRACT §1),
/// with the counter that rises only when the body changes and the age of the fact.
#[derive(Clone, Debug)]
pub struct Section {
    pub counter: u64,
    pub body: Arc<Value>,
    /// the game hour the body was read at (every fact carries its age)
    pub hour: GameHour,
    /// the section could not be read in this picture (torn, stale, not available): its lanes do
    /// not run this hour; the body is never an older one dressed as new
    pub error: Option<String>,
}

/// One immutable picture of one game hour, shared by every lane.
#[derive(Clone, Debug, Default)]
pub struct Picture {
    pub hour: GameHour,
    /// `hoi4_snapshot`'s image generation; 0 when built from single reads
    pub generation: u64,
    pub sections: BTreeMap<String, Section>,
    /// sections whose counter rose since the previous picture
    pub changed: BTreeSet<String>,
    /// extra reads the lanes declared ("tool args" -> body), made once this hour
    pub extra: BTreeMap<String, Arc<Value>>,
    /// the game hour each extra read is of: the hour its body states, else the game's hour right
    /// after the extra reads (they are made after the sections, so may be of a later hour)
    pub extra_hour: BTreeMap<String, GameHour>,
    /// wall milliseconds the picture took to build
    pub build_ms: f64,
    /// the snapshot's own timing (its `ms`: total, capture and per section), for the hour row
    pub server_ms: Value,
    /// the game session's type the snapshot states: single_player, host, client or unknown ("" from single
    /// reads). Outside single player the core does not own the clock: the host's runs.
    pub session: String,
}

impl Picture {
    /// A section's body when it was read in this picture without error.
    pub fn get(&self, section: &str) -> Option<&Value> {
        self.sections
            .get(section)
            .filter(|s| s.error.is_none())
            .map(|s| s.body.as_ref())
    }
    /// Game hours since the section's body was read (None: not in the picture).
    pub fn age_hours(&self, section: &str) -> Option<GameHour> {
        self.sections
            .get(section)
            .map(|s| self.hour.saturating_sub(s.hour))
    }
    /// Per fact (a section or an extra read's key) its age in game hours against the picture's
    /// hour (negative: read after the image), for the decision record; absent facts are left out.
    pub fn fact_ages<'a>(&self, facts: impl IntoIterator<Item = &'a String>) -> Value {
        let ages: serde_json::Map<String, Value> = facts
            .into_iter()
            .filter_map(|f| {
                let h = self
                    .sections
                    .get(f)
                    .map(|s| s.hour)
                    .or_else(|| self.extra_hour.get(f).copied())?;
                Some((f.clone(), json!(self.hour - h)))
            })
            .collect();
        Value::Object(ages)
    }
    /// How many game hours apart the facts of this picture are (sections and extra reads).
    pub fn spread_hours(&self) -> GameHour {
        let hours = || {
            self.sections
                .values()
                .map(|s| s.hour)
                .chain(self.extra_hour.values().copied())
                .chain(std::iter::once(self.hour))
        };
        hours().max().unwrap_or(self.hour) - hours().min().unwrap_or(self.hour)
    }
    /// An extra read's body.
    pub fn extra(&self, tool: &str, args: &Value) -> Option<&Value> {
        self.extra.get(&extra_key(tool, args)).map(|v| v.as_ref())
    }
}

/// The reads another reader of this process (the old tick) may take from the core's picture
/// instead of the game: every section the core reads in its hour but the clock and the panel
/// reads, and the extra reads, each by exactly its tool and arguments (a body is that call's
/// answer). The old tick's run was its reads (campaign of 1939.08-1940.07: 6,895 reads from the
/// game in 70 runs, 17 s of wall a run, a run every 4-5 game days, 30-38 lanes a day without a
/// turn): a read the core made this hour is not made again.
pub const PICTURE_SERVED: [&str; 21] = [
    "hoi4_armies",
    "hoi4_wars",
    "hoi4_decisions_state",
    "hoi4_events",
    "hoi4_country_status",
    "hoi4_battles",
    "hoi4_supply",
    "hoi4_production_lines",
    "hoi4_production_shortages",
    "hoi4_stockpile",
    "hoi4_construction_queue",
    "hoi4_research",
    "hoi4_alerts",
    "hoi4_diplomacy_state",
    "hoi4_fleets",
    "hoi4_air",
    "hoi4_commanders",
    "hoi4_occupation",
    "hoi4_mios",
    "hoi4_special_projects",
    "hoi4_focus_completed",
];

/// One read of a published picture: its game hour, when the picture was built (wall), the body.
#[derive(Clone, Debug)]
pub struct PublishedRead {
    pub hour: GameHour,
    pub built: std::time::Instant,
    pub body: Arc<Value>,
}

struct Published {
    hour: GameHour,
    built: std::time::Instant,
    reads: BTreeMap<String, Arc<Value>>,
}

fn published() -> &'static std::sync::Mutex<BTreeMap<String, Published>> {
    static P: std::sync::OnceLock<std::sync::Mutex<BTreeMap<String, Published>>> =
        std::sync::OnceLock::new();
    P.get_or_init(Default::default)
}

/// The core of run `run` publishes its picture's [`PICTURE_SERVED`] reads (sections read without
/// error, and extra reads), keyed as `extra_key(tool, args)`. Bodies are shared, not copied.
pub fn publish(run: &str, pic: &Picture) {
    let mut reads = BTreeMap::new();
    for (name, s) in &pic.sections {
        let Some((tool, args)) = section_tool(name) else {
            continue;
        };
        if s.error.is_none() && s.hour >= pic.hour && PICTURE_SERVED.contains(&tool) {
            reads.insert(extra_key(tool, &args), s.body.clone());
        }
    }
    for (key, body) in &pic.extra {
        let tool = key.split_once(' ').map_or(key.as_str(), |(t, _)| t);
        if PICTURE_SERVED.contains(&tool) {
            reads.insert(key.clone(), body.clone());
        }
    }
    let p = Published {
        hour: pic.hour,
        built: std::time::Instant::now(),
        reads,
    };
    published()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(run.to_string(), p);
}

/// The read `tool args` of run `run`'s last published picture, if it holds it.
pub fn published_read(run: &str, tool: &str, args: &Value) -> Option<PublishedRead> {
    let map = published().lock().unwrap_or_else(|e| e.into_inner());
    let p = map.get(run)?;
    let body = p.reads.get(&extra_key(tool, args))?.clone();
    Some(PublishedRead {
        hour: p.hour,
        built: p.built,
        body,
    })
}

/// A request id the server takes (ASCII letters, digits and `-_.:`, at most 96 bytes) for an
/// order id that names a game object by its shown name (a template "Leichte Division", a
/// "Fallschirmjäger" one): other characters become `_`, and an id changed or cut that way ends in
/// a hash of the whole, so two names never share one id. Ids already valid are kept as they are.
pub fn request_id(raw: &str) -> String {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b"-_.:".contains(&b);
    if raw.len() <= 96 && !raw.is_empty() && raw.bytes().all(ok) {
        return raw.to_string();
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    raw.hash(&mut h);
    let tail = format!(".{:016x}", h.finish());
    let clean: String = raw
        .chars()
        .map(|c| if c.is_ascii() && ok(c as u8) { c } else { '_' })
        .collect();
    let keep = 96 - tail.len();
    let mut head: String = clean.chars().take(keep).collect();
    head.push_str(&tail);
    head
}

/// The key of an extra read.
pub fn extra_key(tool: &str, args: &Value) -> String {
    format!("{tool} {args}")
}

/// The sections of CONTRACT §1: section -> (read tool, arguments). A section's body is exactly
/// that tool's answer, so the fallback reads the tool. Sized to the game, not to a language
/// model: each list at its read's maximum (the snapshot, asked `sized: "game"`, also reads every
/// page and marks a section still cut short `truncated`).
pub fn section_tool(section: &str) -> Option<(&'static str, Value)> {
    Some(match section {
        "clock" => ("hoi4_overview", json!({})),
        "country" => ("hoi4_country_status", json!({})),
        "wars" => ("hoi4_wars", json!({})),
        "armies" => ("hoi4_armies", json!({"threat": false})),
        "battles" => ("hoi4_battles", json!({"limit": 200})),
        "supply" => ("hoi4_supply", json!({"summary": true})),
        "production" => ("hoi4_production_lines", json!({"limit": 128})),
        "shortages" => ("hoi4_production_shortages", json!({})),
        "stockpile" => ("hoi4_stockpile", json!({})),
        "construction" => ("hoi4_construction_queue", json!({"limit": 128})),
        "research" => ("hoi4_research", json!({})),
        "focus" => ("hoi4_focus_completed", json!({"limit": 100})),
        "politics" => ("hoi4_politics_options", json!({})),
        "events" => ("hoi4_events", json!({})),
        "alerts" => ("hoi4_alerts", json!({})),
        "diplomacy" => ("hoi4_diplomacy_state", json!({})),
        "fleets" => ("hoi4_fleets", json!({})),
        "air" => ("hoi4_air", json!({})),
        "commanders" => ("hoi4_commanders", json!({})),
        "occupation" => ("hoi4_occupation", json!({})),
        "mios" => ("hoi4_mios", json!({})),
        "special_projects" => ("hoi4_special_projects", json!({})),
        _ => return None,
    })
}

/// Builds one picture a game hour. Holds the previous picture's counters (`since`) so the
/// snapshot answers only what changed; falls back to single reads (one per section) when the
/// server has no `hoi4_snapshot` (an older server, Linux, Windows).
#[derive(Default)]
pub struct PictureBuilder {
    held: BTreeMap<String, Section>,
    /// fallback counters: a body hash per section
    hashes: BTreeMap<String, u64>,
    /// the server answered `hoi4_snapshot` (None: not tried yet)
    snapshot: Option<bool>,
}

/// The hour a body states it is of (`date_raw`, `date.raw`), if it states one.
fn stated_hour(body: &Value) -> Option<GameHour> {
    body["date_raw"]
        .as_i64()
        .or_else(|| body["date"]["raw"].as_i64())
}

/// Dates the picture's extra reads: by the hour a body states, else by the game's clock read once
/// after them (the picture's hour when the clock cannot be read).
fn date_extra(tools: &dyn Tools, pic: &mut Picture) {
    if pic.extra.is_empty() {
        return;
    }
    let mut after = None;
    let keys: Vec<String> = pic.extra.keys().cloned().collect();
    for key in keys {
        let hour = match stated_hour(&pic.extra[&key]) {
            Some(h) => h,
            None => *after.get_or_insert_with(|| {
                tools
                    .call("hoi4_overview", &json!({}))
                    .ok()
                    .and_then(|c| stated_hour(&c))
                    .unwrap_or(pic.hour)
            }),
        };
        pic.extra_hour.insert(key, hour);
    }
}

fn hash_of(v: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.to_string().hash(&mut h);
    h.finish()
}

impl PictureBuilder {
    /// The picture of the game's current hour with `sections` and the extra reads `extra`.
    pub fn build(
        &mut self,
        tools: &dyn Tools,
        sections: &BTreeSet<String>,
        extra: &[(String, Value)],
    ) -> Result<Picture> {
        let began = std::time::Instant::now();
        let mut want: BTreeSet<String> = sections.clone();
        want.insert("clock".into());
        let mut pic = Picture::default();
        let from_snapshot = self.snapshot != Some(false)
            && {
                let since: serde_json::Map<String, Value> = self
                    .held
                    .iter()
                    .filter(|(k, s)| want.contains(*k) && s.error.is_none())
                    .map(|(k, s)| (k.clone(), json!(s.counter)))
                    .collect();
                match tools.call(
                "hoi4_snapshot",
                &json!({"sections": want.iter().collect::<Vec<_>>(), "since": since, "sized": "game"}),
            ) {
                Ok(ans) => {
                    self.snapshot = Some(true);
                    self.take_snapshot(&ans, &want, &mut pic);
                    true
                }
                Err(e) if e.code == "unknown_tool" || e.code == "not_available" => {
                    self.snapshot = Some(false);
                    false
                }
                Err(e) => return Err(e),
            }
            };
        if !from_snapshot {
            self.take_single(tools, &want, &mut pic);
        }
        for (tool, args) in extra {
            let key = extra_key(tool, args);
            if pic.extra.contains_key(&key) {
                continue;
            }
            if let Ok(body) = tools.call(tool, args) {
                pic.extra.insert(key, Arc::new(body));
            }
        }
        date_extra(tools, &mut pic);
        pic.build_ms = began.elapsed().as_secs_f64() * 1000.0;
        Ok(pic)
    }

    fn take_snapshot(&mut self, ans: &Value, want: &BTreeSet<String>, pic: &mut Picture) {
        pic.hour = ans["date_raw"].as_i64().unwrap_or(0);
        pic.server_ms = ans["ms"].clone();
        pic.session = ans["session"].as_str().unwrap_or_default().to_string();
        pic.generation = ans["image"]["generation"].as_u64().unwrap_or(0);
        for name in want {
            let row = &ans["sections"][name];
            let counter = row["counter"].as_u64().unwrap_or(0);
            let held = self.held.get(name);
            // the hour the server dates this section's body by (a body kept on its cadence: when it was
            // read; a section read live after the image: that later hour); the picture's when absent
            let hour = row["hour"].as_i64().unwrap_or(pic.hour);
            let section = if let Some(err) = row["error"]["code"].as_str() {
                Section {
                    counter: held.map_or(0, |h| h.counter),
                    body: Arc::new(Value::Null),
                    hour,
                    error: Some(err.to_string()),
                }
            } else if row["changed"] == json!(false) && row["body"].is_null() {
                // unchanged since our copy: the held body, dated as the server dates it now (a quiet
                // section confirmed by this image is of its hour, not of the hour it last changed)
                match held {
                    Some(h) => Section { hour, ..h.clone() },
                    None => continue,
                }
            } else {
                Section {
                    counter,
                    body: Arc::new(row["body"].clone()),
                    hour,
                    error: None,
                }
            };
            if held.is_none_or(|h| h.counter != section.counter) {
                pic.changed.insert(name.clone());
            }
            self.held.insert(name.clone(), section.clone());
            pic.sections.insert(name.clone(), section);
        }
    }

    fn take_single(&mut self, tools: &dyn Tools, want: &BTreeSet<String>, pic: &mut Picture) {
        // the clock first: every section of this picture is stamped with its hour
        let clock = tools.call("hoi4_overview", &json!({}));
        pic.hour = clock
            .as_ref()
            .ok()
            .and_then(|c| c["date"]["raw"].as_i64())
            .unwrap_or(0);
        for name in want {
            let Some((tool, args)) = section_tool(name) else {
                continue;
            };
            let read = if name == "clock" {
                match &clock {
                    Ok(v) => Ok(v.clone()),
                    Err(e) => Err(crate::error::Error::new(e.code, e.message.clone())),
                }
            } else {
                tools.call(tool, &args)
            };
            let held = self.held.get(name);
            let section = match read {
                Ok(body) => {
                    let h = hash_of(&body);
                    let counter = match (held, self.hashes.get(name)) {
                        (Some(prev), Some(ph)) if *ph == h => prev.counter,
                        (Some(prev), _) => prev.counter + 1,
                        (None, _) => 1,
                    };
                    self.hashes.insert(name.clone(), h);
                    Section {
                        counter,
                        body: Arc::new(body),
                        hour: pic.hour,
                        error: None,
                    }
                }
                Err(e) => Section {
                    counter: held.map_or(0, |h| h.counter),
                    body: Arc::new(Value::Null),
                    hour: pic.hour,
                    error: Some(e.code.to_string()),
                },
            };
            if held.is_none_or(|h| h.counter != section.counter) {
                pic.changed.insert(name.clone());
            }
            self.held.insert(name.clone(), section.clone());
            pic.sections.insert(name.clone(), section);
        }
    }
}

/// How the next picture shows an order applied: the value at `path` (a JSON pointer into the
/// section's body) satisfies `test`.
#[derive(Clone, Debug, PartialEq)]
pub struct Expect {
    pub section: String,
    pub path: String,
    pub test: ExpectTest,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExpectTest {
    Equals(Value),
    Present,
    Absent,
}

impl Expect {
    /// Whether the picture shows it (None: the section is not in the picture).
    pub fn holds(&self, pic: &Picture) -> Option<bool> {
        let body = pic.get(&self.section)?;
        let at = body.pointer(&self.path);
        Some(match &self.test {
            ExpectTest::Equals(v) => at == Some(v),
            ExpectTest::Present => at.is_some_and(|v| !v.is_null()),
            ExpectTest::Absent => at.is_none_or(Value::is_null),
        })
    }
}

/// One order a lane wants sent: exactly a typed tool and its arguments, plus what the core needs
/// to resolve conflicts, keep the invariants and verify it.
#[derive(Clone, Debug)]
pub struct Order {
    /// lane-unique and stable for the same intent (request_id = run:hour:id)
    pub id: String,
    pub lane: &'static str,
    pub tool: String,
    pub args: Value,
    /// what it acts on: "army:X", "division:N", "slot:research:2", "line:7", "state:54" ...
    pub objects: Vec<String>,
    /// the facts that justify it, as a stable key; a refused order is not sent again while its
    /// cause is unchanged
    pub cause: String,
    /// the lane's value of it: the tie-break between lanes on one object
    pub value: f64,
    /// the sections it was decided on: an order built on a fact older than `max_age` is not sent
    pub facts: Vec<String>,
    pub max_age: GameHour,
    pub expect: Option<Expect>,
    /// the kind of order this one reverses on the same objects (merge <-> split, add <-> remove)
    pub undoes: Option<String>,
    /// what it spends: (pool, amount); pools are political_power, command_power,
    /// experience:<army|navy|air> and equipment:<name>. The game checks every order of a batch
    /// against the pools as they stood before the batch, so the core keeps the running budget
    pub spends: Vec<(String, f64)>,
    /// a pool owner's order whose in-process route was refused may go ONCE alone by the input
    /// route (its lane marks the first try of an object; the next refusal holds it)
    pub input_once: bool,
}

impl Order {
    pub fn new(lane: &'static str, id: impl Into<String>, tool: &str, args: Value) -> Self {
        Self {
            id: id.into(),
            lane,
            tool: tool.into(),
            args,
            objects: Vec::new(),
            cause: String::new(),
            value: 0.0,
            facts: Vec::new(),
            max_age: 24,
            expect: None,
            undoes: None,
            spends: Vec::new(),
            input_once: false,
        }
    }
}

/// What became of an order; handed back to its lane at its next turn.
#[derive(Clone, Debug, PartialEq)]
pub enum Result_ {
    Applied,
    /// with the game's, the module's or a rule's code (a rule's name for an invariant)
    Refused(String),
    Diverged(String),
    /// posted, not yet visible: never sent again
    Pending,
    /// not sent this hour (another lane's order on the object won, or the batch was cut)
    Deferred(String),
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub id: String,
    pub lane: &'static str,
    pub tool: String,
    pub hour: GameHour,
    pub result: Result_,
}

/// A memory write a lane asks for (applied by the core after the batch): intents for the
/// unit-control layer (`intent:<division or army>`), requests, notes.
#[derive(Clone, Debug)]
pub struct MemoryWrite {
    pub key: String,
    pub value: Value,
}

/// A request to an answerer outside the lane (a model, a responder, another process): it always
/// carries a deadline and a default that runs itself when the deadline passes unanswered.
#[derive(Clone, Debug)]
pub struct Request {
    pub key: String,
    pub answerer: String,
    pub deadline: GameHour,
    pub default: Order,
}

/// An assumption a goal or an operation rests on, re-checked from every picture; a broken one
/// ends or re-plans its owner by rule (`Lane::on_broken`).
#[derive(Clone, Debug)]
pub struct Assumption {
    pub id: String,
    /// the goal or operation that rests on it
    pub owner: String,
    /// a plan predicate (crate::plan_predicate syntax) that must stay true
    pub predicate: String,
}

/// What a lane gives back for one hour.
#[derive(Default, Debug)]
pub struct Decision {
    pub orders: Vec<Order>,
    pub writes: Vec<MemoryWrite>,
    pub requests: Vec<Request>,
    /// the lane's own decision records (choices that are not one order: an allocation, an
    /// operation's phase, a hold); the core stamps them (v, hour, picture, unix_ms, by) and
    /// appends them to the decision record
    pub records: Vec<Value>,
}

/// The read-only view of the executor's memory a lane decides on (today's `State` behind
/// accessors; lanes write only through their `Decision`).
pub trait Memory {
    fn get(&self, key: &str) -> Option<&Value>;
    fn hour_of(&self, key: &str) -> Option<GameHour>;
}

impl Memory for BTreeMap<String, Value> {
    fn get(&self, key: &str) -> Option<&Value> {
        BTreeMap::get(self, key)
    }
    fn hour_of(&self, key: &str) -> Option<GameHour> {
        BTreeMap::get(self, key).and_then(Value::as_i64)
    }
}

/// A lane: pure over the picture, the memory, the plan and its last outcomes. No tool calls, no
/// sleeps, no model waits (a lane that wants the model writes a `Request` and keeps deciding
/// with its computed default). `Send`: the core lives in the session's state across runs.
pub trait Lane: Send {
    fn name(&self) -> &'static str;
    /// the sections it reads
    fn sections(&self) -> &[&'static str];
    /// reads that are not sections ((tool, args)); made once an hour, shared by every lane
    fn extra_reads(&self, _pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        Vec::new()
    }
    /// whether it runs this hour: by default when one of its sections changed
    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        self.sections().iter().any(|s| pic.changed.contains(*s))
    }
    /// the assumptions its goals and operations rest on
    fn assumptions(&self, _mem: &dyn Memory) -> Vec<Assumption> {
        Vec::new()
    }
    fn decide(
        &mut self,
        pic: &Picture,
        mem: &dyn Memory,
        plan: &Value,
        outcomes: &[Outcome],
        broken: &[Assumption],
    ) -> Decision;
}

/// One lane order per object per hour: the highest value wins, the others are deferred (and told
/// which order won). Orders without objects never conflict. Stable: equal values keep lane order.
pub fn resolve_objects(orders: Vec<Order>) -> (Vec<Order>, Vec<(Order, String)>) {
    let mut idx: Vec<usize> = (0..orders.len()).collect();
    idx.sort_by(|a, b| orders[*b].value.total_cmp(&orders[*a].value).then(a.cmp(b)));
    let mut taken: BTreeMap<String, String> = BTreeMap::new();
    let mut keep = vec![true; orders.len()];
    let mut why: Vec<Option<String>> = vec![None; orders.len()];
    for i in idx {
        let o = &orders[i];
        if let Some((obj, by)) = o
            .objects
            .iter()
            .find_map(|k| taken.get(k).map(|by| (k.clone(), by.clone())))
        {
            keep[i] = false;
            why[i] = Some(format!("deferred:object {obj} taken by {by}"));
            continue;
        }
        for k in &o.objects {
            taken.insert(k.clone(), format!("{}/{}", o.lane, o.id));
        }
    }
    let mut sent = Vec::new();
    let mut held = Vec::new();
    for (i, o) in orders.into_iter().enumerate() {
        if keep[i] {
            sent.push(o);
        } else {
            held.push((o, why[i].take().unwrap_or_default()));
        }
    }
    (sent, held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use std::cell::RefCell;

    struct Fake {
        replies: BTreeMap<String, Value>,
        calls: RefCell<Vec<(String, Value)>>,
    }
    impl Tools for Fake {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls.borrow_mut().push((name.into(), args.clone()));
            self.replies
                .get(name)
                .cloned()
                .ok_or_else(|| Error::new("unknown_tool", name))
        }
    }

    fn fake(replies: Vec<(&str, Value)>) -> Fake {
        Fake {
            replies: replies.into_iter().map(|(k, v)| (k.into(), v)).collect(),
            calls: RefCell::new(Vec::new()),
        }
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn without_the_snapshot_tool_the_picture_is_one_read_a_section_and_counts_changes() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"date": {"raw": 100}})),
            ("hoi4_armies", json!({"armies": [{"name": "A"}]})),
            ("hoi4_wars", json!({"wars": []})),
        ]);
        let mut b = PictureBuilder::default();
        let p = b.build(&tools, &set(&["armies", "wars"]), &[]).unwrap();
        assert_eq!(p.hour, 100);
        assert_eq!(p.get("armies").unwrap()["armies"][0]["name"], "A");
        assert!(p.changed.contains("armies") && p.changed.contains("wars"));
        let n = tools.calls.borrow().len();
        // snapshot tried once, then the clock and two sections
        assert_eq!(n, 4, "{:?}", tools.calls.borrow());
        let p2 = b.build(&tools, &set(&["armies", "wars"]), &[]).unwrap();
        assert!(p2.changed.is_empty(), "nothing changed: {:?}", p2.changed);
        assert_eq!(
            tools.calls.borrow().len(),
            n + 3,
            "the snapshot is not tried again"
        );
    }

    #[test]
    fn the_snapshot_keeps_a_held_body_when_its_counter_did_not_move() {
        let tools = fake(vec![(
            "hoi4_snapshot",
            json!({"date_raw": 200, "image": {"generation": 7}, "sections": {
                "clock": {"counter": 9, "changed": true, "body": {"date": {"raw": 200}}},
                "armies": {"counter": 41, "changed": true, "body": {"armies": []}}}}),
        )]);
        let mut b = PictureBuilder::default();
        let p = b.build(&tools, &set(&["armies"]), &[]).unwrap();
        assert_eq!(p.generation, 7);
        assert!(p.changed.contains("armies"));
        let tools2 = fake(vec![(
            "hoi4_snapshot",
            json!({"date_raw": 201, "image": {"generation": 8}, "sections": {
                "clock": {"counter": 10, "changed": true, "body": {"date": {"raw": 201}}},
                "armies": {"counter": 41, "changed": false, "body": null}}}),
        )]);
        let p2 = b.build(&tools2, &set(&["armies"]), &[]).unwrap();
        assert_eq!(p2.get("armies"), Some(&json!({"armies": []})));
        assert!(!p2.changed.contains("armies"));
        assert_eq!(
            p2.age_hours("armies"),
            Some(0),
            "an unchanged section is confirmed as of this image"
        );
        let sent = &tools2.calls.borrow()[0].1;
        assert_eq!(sent["since"]["armies"], 41);
    }

    #[test]
    fn each_section_carries_the_hour_the_server_dates_it_by_not_the_pictures() {
        let mut b = PictureBuilder::default();
        let first = fake(vec![(
            "hoi4_snapshot",
            json!({"date_raw": 300, "image": {"generation": 1}, "sections": {
                "clock": {"counter": 1, "changed": true, "body": {}, "hour": 300},
                "supply": {"counter": 4, "changed": true, "body": {"s": 1}, "hour": 300}}}),
        )]);
        b.build(&first, &set(&["supply"]), &[]).unwrap();
        // two hours on: supply kept on its cadence (dated 300), armies read live an hour after the image
        let tools = fake(vec![
            (
                "hoi4_snapshot",
                json!({"date_raw": 302, "image": {"generation": 3}, "sections": {
                    "clock": {"counter": 2, "changed": true, "body": {}, "hour": 302},
                    "supply": {"counter": 4, "changed": false, "body": null, "hour": 300},
                    "armies": {"counter": 9, "changed": true, "body": {"armies": []}, "hour": 303}}}),
            ),
            ("hoi4_overview", json!({"date": {"raw": 304}})),
            ("hoi4_coasts", json!({"coasts": []})),
        ]);
        let p = b
            .build(
                &tools,
                &set(&["supply", "armies"]),
                &[("hoi4_coasts".into(), json!({}))],
            )
            .unwrap();
        assert_eq!(
            p.sections["supply"].hour, 300,
            "a kept body keeps its own hour"
        );
        assert_eq!(p.age_hours("supply"), Some(2));
        assert_eq!(p.sections["armies"].hour, 303);
        assert_eq!(p.extra_hour[&extra_key("hoi4_coasts", &json!({}))], 304);
        assert_eq!(p.spread_hours(), 4);
        let ages = p.fact_ages(&[
            "supply".to_string(),
            "armies".to_string(),
            "none".to_string(),
        ]);
        assert_eq!(ages, json!({"supply": 2, "armies": -1}));
    }

    #[test]
    fn a_section_that_fails_is_absent_never_an_old_body() {
        let tools = fake(vec![("hoi4_overview", json!({"date": {"raw": 5}}))]);
        let mut b = PictureBuilder::default();
        let p = b.build(&tools, &set(&["wars"]), &[]).unwrap();
        assert!(p.get("wars").is_none());
        assert!(p.sections["wars"].error.is_some());
    }

    #[test]
    fn one_order_per_object_an_hour_the_higher_value_wins() {
        let mut a = Order::new("war", "a", "hoi4_army_move", json!({}));
        a.objects = vec!["army:X".into()];
        a.value = 1.0;
        let mut b = Order::new("structure", "b", "hoi4_army_merge", json!({}));
        b.objects = vec!["army:X".into(), "army:Y".into()];
        b.value = 2.0;
        let c = Order::new("research", "c", "hoi4_research_start", json!({}));
        let (sent, held) = resolve_objects(vec![a, b, c]);
        assert_eq!(
            sent.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            vec!["b", "c"]
        );
        assert_eq!(held[0].0.id, "a");
        assert!(held[0].1.contains("structure/b"), "{}", held[0].1);
    }

    #[test]
    fn an_expectation_is_read_from_the_next_picture() {
        let mut p = Picture::default();
        p.sections.insert(
            "research".into(),
            Section {
                counter: 1,
                body: Arc::new(json!({"slots": [{"researching": "radio"}]})),
                hour: 0,
                error: None,
            },
        );
        let e = Expect {
            section: "research".into(),
            path: "/slots/0/researching".into(),
            test: ExpectTest::Equals(json!("radio")),
        };
        assert_eq!(e.holds(&p), Some(true));
        let gone = Expect {
            section: "air".into(),
            path: "/x".into(),
            test: ExpectTest::Present,
        };
        assert_eq!(gone.holds(&p), None);
    }
}
