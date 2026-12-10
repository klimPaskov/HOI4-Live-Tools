//! Replay gate (coordinator 8, 9 Dec 2026; c8/b-evidence/GATE.md): the executor's decisions at a
//! recorded moment of a real run, with no game and no model. A moment is a slice of the run's
//! records under `native/tests/replay/<date>/`, written by the extractor
//! (`c8/c-builder/extract_replay.py`, which reads the records and never edits them):
//!
//! - `snapshot.json`: the run's state snapshot sections the gate reads, and the active phase
//! - `plan.json`: `{"set", "remove"}` over `plan_base.json` (the plan as the host last set it)
//! - `issues_open.json`: the monitor's issues folded up to the moment
//! - `bodies.jsonl`: the recorded read replies near the moment (tool, args, body)
//! - `states.json`: the own states with their positions (hoi4_states of the own tag)
//! - `memory.json`: the run's plan_state.json, work dated at or before the moment
//! - `routes.json`: how the run's tool layer carried each order tool (by the game's own command
//!   or through the input), from the run's successful order replies
//!
//! [`ReplayTools`] answers reads from those bodies and records every order, answered Verified
//! with the run's own route for that tool (`backend: "inprocess"` or `"gui"`; a tool the run
//! never carried needs the input). The replay runs through the live cost meter ([`Metered`]),
//! so the live table of which order needs the exclusive input (`tool_last_input`, the input
//! count the tick rations) is filled by the live code from those replies, not from a list here.
//! What it cannot prove: that an order executes in the game, how the game answers it, the wall
//! time an input order takes (the tick's wall budgets never cut a replay tick), and what the
//! player chooses.
use super::*;
use std::cell::RefCell;
use std::path::PathBuf;

fn fixture(date: &str, file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("replay")
        .join(date)
        .join(file)
}

fn read_json(path: &std::path::Path) -> Value {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("replay fixture {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("replay fixture {}: {e}", path.display()))
}

/// The recorded game at one moment: reads from the run's bodies, orders recorded.
pub(super) struct ReplayTools {
    pub(super) reads: Vec<(String, Value, Value)>,
    pub(super) tag: String,
    pub(super) states: Value,
    snap: Value,
    /// every order sent (tool, args without the lease and request id), in order
    pub(super) acts: RefCell<Vec<(String, Value)>>,
    /// tool -> whether the run's tool layer carried its orders in process (routes.json)
    routes: HashMap<String, bool>,
    /// per order of `acts`: whether its route needed the input
    pub(super) input: RefCell<Vec<bool>>,
    /// reads with no recorded or synthesized answer (answered `replay_unrecorded`)
    pub(super) unrecorded: RefCell<Vec<String>>,
    /// the whole tick (`Moment::ticks`): a read the moment did not record answers empty (an
    /// empty answer is what a quiet game returns), named in `unrecorded`
    pub(super) fill: std::cell::Cell<bool>,
    /// recorded refusals: tool -> the errors its next orders get, in order (the run's own
    /// refusals, so a test sees what the executor does after one); an order past them is Verified
    pub(super) refuse: RefCell<HashMap<String, Vec<Error>>>,
    /// events an order answered Verified: closed in later `hoi4_events` reads (the one game
    /// reaction the replay models: an answered event window is gone)
    pub(super) answered: RefCell<Vec<String>>,
    /// synthetic order answers: tool -> the bodies its next orders get, in order (shaped as the
    /// tool's documented answers); an order past them is a plain Verified
    pub(super) answers: RefCell<HashMap<String, Vec<Value>>>,
    /// a live run's own order answers per tool and army (`answers.json` of a moment): the
    /// army's next order of that tool gets the next one, refusals included (w15b: six of seven
    /// pocket offensives refused plan_parent_unknown); an offensive that names its
    /// `parent_order` is past the refusal (the tool's documented answer); past them Verified
    pub(super) live: RefCell<HashMap<String, Vec<std::result::Result<Value, Error>>>>,
    /// D12: the orders the server's own argument rules refuse (`arg_check::check`, the check
    /// the server runs first): answered `invalid_arguments` as live, and a tick that sent one
    /// fails the gate (`Moment::ticks`)
    pub(super) contract: RefCell<Vec<String>>,
    /// coordinator 9, 07:47 (as live): an order past the queues is answered with the server's
    /// own sample for it (`answer_shapes`), re-keyed to the order's army, divisions, state and
    /// province, and its `will_be_retaken` from the army's plan rows of the latest
    /// `hoi4_armies` read, instead of a bare Verified
    pub(super) as_live: std::cell::Cell<bool>,
    /// the responsive game (plan_replay_game): when on, orders change it and the reads it
    /// models answer from it (`Moment::game_on`)
    pub(super) game: RefCell<Option<super::plan_replay_game::Game>>,
}

/// The sample variant the server answers `name` with for these arguments, if it has one.
fn sample_name(name: &str, a: &Value) -> Option<&'static str> {
    let named = a["divisions"].as_array().is_some_and(|d| !d.is_empty());
    Some(match name {
        "hoi4_army_move" if a["hold"] == json!(true) => "hoi4_army_move.hold",
        "hoi4_army_move" => "hoi4_army_move",
        "hoi4_army_detach" if a["into"].is_string() => "hoi4_army_detach.return",
        "hoi4_army_detach" => "hoi4_army_detach",
        "hoi4_army_front" if named => "hoi4_army_front.divisions",
        "hoi4_army_offensive" => "hoi4_army_offensive",
        // (an air mission's answer carries the reach the server computes from the wings' bases
        // and the region: a re-keyed sample would invent it; air tests queue their answers)
        _ => return None,
    })
}

/// The server's sample answer for an order, re-keyed to the order (`ReplayTools::as_live`):
/// the sample's division ids become the order's (in order), its army and `into` the order's,
/// `state_id` / `province_id` and numeric `divisions` the order's, and `will_be_retaken` the
/// army's area defence (its id) from `plan`, or null when the army has none; a hold move's
/// `unassigned` is what the named divisions' `plan_order` (`held`, the latest division rows)
/// held, each read back 0 afterwards, as the server reports it.
pub(super) fn live_answer(
    name: &str,
    a: &Value,
    plan: &Value,
    held: &HashMap<String, i64>,
) -> Option<Value> {
    let mut body = crate::answer_shapes::sample(sample_name(name, a)?)?;
    let action = body["receipt"]["action"].clone();
    let ours = strings(a, "divisions");
    let mut ids: HashMap<String, String> = HashMap::new();
    for (i, d) in strings(&action, "divisions").iter().enumerate() {
        if let Some(o) = ours.get(i) {
            ids.insert(d.clone(), o.clone());
        }
    }
    let mut names: HashMap<String, Value> = HashMap::new();
    for k in ["army", "into"] {
        if let (Some(from), true) = (action[k].as_str(), a[k].is_string()) {
            names.insert(from.to_string(), a[k].clone());
        }
    }
    fn walk(
        v: &mut Value,
        ids: &HashMap<String, String>,
        names: &HashMap<String, Value>,
        a: &Value,
        n: usize,
    ) {
        match v {
            Value::String(x) => {
                if let Some(o) = ids.get(x.as_str()) {
                    *x = o.clone();
                } else if let Some(o) = names.get(x.as_str()) {
                    *v = o.clone();
                }
            }
            Value::Array(xs) => {
                for x in xs {
                    walk(x, ids, names, a, n);
                }
            }
            Value::Object(m) => {
                let keys: Vec<String> = m.keys().cloned().collect();
                for k in keys {
                    let mut x = m.remove(&k).unwrap_or(Value::Null);
                    walk(&mut x, ids, names, a, n);
                    if (k == "state_id" || k == "province_id") && a[&k].is_i64() && x.is_i64() {
                        x = a[&k].clone();
                    }
                    if k == "divisions" && x.is_u64() && n > 0 {
                        x = json!(n);
                    }
                    m.insert(ids.get(&k).cloned().unwrap_or(k), x);
                }
            }
            _ => {}
        }
    }
    walk(&mut body, &ids, &names, a, ours.len());
    if body["unassigned"].is_object() {
        let mut by: BTreeMap<i64, Vec<String>> = BTreeMap::new();
        for d in &ours {
            if let Some(o) = held.get(d).filter(|o| **o > 0) {
                by.entry(*o).or_default().push(d.clone());
            }
        }
        body["unassigned"]["orders"] = by
            .iter()
            .map(|(o, ds)| {
                json!({"order": o, "divisions": ds,
                    "plan_order_after": ds.iter().map(|d| (d.clone(), json!(0)))
                        .collect::<serde_json::Map<_, _>>()})
            })
            .collect();
        body["unassigned"]["count"] = json!(by.values().map(Vec::len).sum::<usize>());
        body["unassigned"]["still_held"] = json!([]);
    }
    // the retake: the order's army's own area defence, as the server reads the army's plan
    let retake = plan
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["kind"] == json!("area_defense"))
        .and_then(|r| r["id"].as_i64());
    for path in ["/unassigned", "/receipt/detail"] {
        if let Some(o) = body.pointer_mut(path).and_then(Value::as_object_mut) {
            if let Some(w) = o.get_mut("will_be_retaken") {
                match retake {
                    Some(id) if w.is_object() => {
                        w["order"] = json!(id);
                        w["at_hour_of_day"] = json!(id % 24);
                    }
                    Some(_) => {}
                    None => *w = Value::Null,
                }
            }
        }
    }
    Some(body)
}

impl ReplayTools {
    fn states_query(&self, args: &Value) -> Value {
        let query = args["query"].as_str().unwrap_or_default();
        let rows: Vec<Value> = list(&self.states, "states")
            .iter()
            .filter(|r| {
                query.is_empty()
                    || query == self.tag
                    || r["state_id"].as_i64().map(|i| i.to_string()).as_deref() == Some(query)
                    // another tag: the own states it controls (what the game's read of its
                    // controlled states would hold of ours)
                    || r["controller"].as_str() == Some(query)
            })
            .cloned()
            .collect();
        json!({"tag": self.tag, "states": rows})
    }

    /// Orders of `tool`.
    pub(super) fn sent(&self, tool: &str) -> Vec<Value> {
        self.acts
            .borrow()
            .iter()
            .filter(|(n, _)| n == tool)
            .map(|(_, a)| a.clone())
            .collect()
    }
}

impl Tools for ReplayTools {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        let mut a = args.clone();
        if let Some(o) = a.as_object_mut() {
            o.remove("lease_token");
        }
        if args.get("request_id").is_some() {
            if let Some(o) = a.as_object_mut() {
                o.remove("request_id");
            }
            self.acts.borrow_mut().push((name.to_string(), a.clone()));
            // D12: the server's argument rules first, as the server applies them
            if let Err(e) = crate::arg_check::check(name, args) {
                self.contract
                    .borrow_mut()
                    .push(format!("{name} {a}: {}", e.message));
                self.input.borrow_mut().push(false);
                return Err(e);
            }
            let in_process = self.routes.get(name).copied().unwrap_or(false);
            self.input.borrow_mut().push(!in_process);
            if let Some(queue) = self.refuse.borrow_mut().get_mut(name) {
                if !queue.is_empty() {
                    return Err(queue.remove(0));
                }
            }
            // the responsive game: the game's refusal, or the answer (the server's sample when
            // as live, else Verified) with what the game did in its detail
            if self.game.borrow().is_some() {
                let before = {
                    let g = self.game.borrow();
                    let g = g.as_ref().expect("game");
                    let plan = g
                        .armies
                        .get(text(&a["army"]))
                        .map(|x| json!(x.plan))
                        .unwrap_or(Value::Null);
                    let held: HashMap<String, i64> = g
                        .divisions
                        .iter()
                        .map(|(id, d)| (id.clone(), d.plan_order))
                        .collect();
                    (plan, held)
                };
                let applied = self
                    .game
                    .borrow_mut()
                    .as_mut()
                    .expect("game")
                    .apply(name, &a);
                if let Some(applied) = applied {
                    let detail = applied?;
                    let mut body = if self.as_live.get() {
                        live_answer(name, &a, &before.0, &before.1)
                    } else {
                        None
                    }
                    .unwrap_or_else(|| json!({"receipt": {"status": "Verified"}}));
                    if !body["receipt"]["detail"].is_object() {
                        body["receipt"]["detail"] = json!({});
                    }
                    for (k, v) in detail.as_object().into_iter().flatten() {
                        body["receipt"]["detail"][k] = v.clone();
                    }
                    body["backend"] = json!(if in_process { "inprocess" } else { "gui" });
                    return Ok(body);
                }
            }
            let key = format!("{name}|{}", text(&a["army"]));
            if a.get("parent_order").is_none() {
                if let Some(queue) = self.live.borrow_mut().get_mut(&key) {
                    if !queue.is_empty() {
                        return queue.remove(0);
                    }
                }
            }
            if let Some(queue) = self.answers.borrow_mut().get_mut(name) {
                if !queue.is_empty() {
                    return Ok(queue.remove(0));
                }
            }
            if self.as_live.get() {
                let plan = self
                    .reads
                    .iter()
                    .rev()
                    .find(|(t, _, _)| t == "hoi4_armies")
                    .and_then(|(_, _, b)| {
                        list(b, "armies")
                            .iter()
                            .find(|r| r["army"] == a["army"])
                            .map(|r| r["plan"].clone())
                    })
                    .unwrap_or(Value::Null);
                let held: HashMap<String, i64> = self
                    .reads
                    .iter()
                    .rev()
                    .find(|(t, _, _)| t == "hoi4_supply")
                    .map(|(_, _, b)| {
                        list(b, "divisions")
                            .iter()
                            .map(|d| {
                                (
                                    text(&d["id"]).to_string(),
                                    d["plan_order"].as_i64().unwrap_or(0),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(body) = live_answer(name, &a, &plan, &held) {
                    return Ok(body);
                }
            }
            if name == "hoi4_event_choose" {
                self.answered
                    .borrow_mut()
                    .push(text(&a["event"]).to_string());
            }
            return Ok(json!({"receipt": {"status": "Verified"},
                "backend": if in_process { "inprocess" } else { "gui" }}));
        }
        // the responsive game's open events: an event closes only when the game takes an answer
        // (the recorded read below, less what was answered, closed an event on any answer: D19)
        if name == "hoi4_events" {
            if let Some(body) = self.game.borrow().as_ref().and_then(|g| g.read(name, &a)) {
                return Ok(body);
            }
            let answered = self.answered.borrow();
            let mut body = self
                .reads
                .iter()
                .rev()
                .find(|(t, _, _)| t == name)
                .map_or_else(|| json!({"events": []}), |(_, _, b)| b.clone());
            if let Some(rows) = body["events"].as_array_mut() {
                rows.retain(|e| !answered.iter().any(|k| k == text(&e["event"])));
            }
            return Ok(body);
        }
        if name == "hoi4_states" {
            let rows = self.states_query(&a);
            if let Some(g) = self.game.borrow().as_ref() {
                return Ok(g.states_rows(&rows));
            }
            return Ok(rows);
        }
        if let Some(body) = self.game.borrow().as_ref().and_then(|g| g.read(name, &a)) {
            return Ok(body);
        }
        if let Some((_, _, body)) = self.reads.iter().find(|(t, x, _)| t == name && *x == a) {
            return Ok(body.clone());
        }
        if let Some((_, _, body)) = self.reads.iter().rev().find(|(t, _, _)| t == name) {
            return Ok(body.clone());
        }
        match name {
            "hoi4_battles" => Ok(json!({
                "player": self.tag,
                "list": self.snap["battles"]["list"],
                "summary": self.snap["battles"]["summary"],
                "battles": self.snap["battles"]["count"]})),
            "hoi4_overview" => Ok(json!({"player": self.tag, "country": self.tag})),
            // a live bed's executor reads in process and records nothing: its army list is the
            // monitor's snapshot of the same moment (`divisions` is the list's `division_count`)
            "hoi4_armies" if self.snap["land"]["armies"].is_array() => {
                let armies: Vec<Value> = list(&self.snap["land"], "armies")
                    .iter()
                    .map(|a| {
                        let mut a = a.clone();
                        if a["division_count"].is_null() {
                            a["division_count"] = a["divisions"].clone();
                        }
                        a
                    })
                    .collect();
                Ok(json!({"armies": armies}))
            }
            _ => {
                self.unrecorded.borrow_mut().push(name.to_string());
                if self.fill.get() {
                    return Ok(json!({}));
                }
                Err(Error::new(
                    "replay_unrecorded",
                    format!("{name}: no recorded reply at this moment"),
                ))
            }
        }
    }
}

/// One recorded moment, ready to run.
pub(super) struct Moment {
    pub(super) state: State,
    pub(super) plan: Value,
    pub(super) tools: ReplayTools,
    pub(super) now: GameHour,
    pub(super) snap: Value,
    pub(super) run_dir: PathBuf,
    /// per tick of [`Moment::run`]: (game hour, the first order of the tick, the first order
    /// after its issue lanes) as indexes into `tools.acts`
    pub(super) marks: Vec<(GameHour, usize, usize)>,
}

impl Drop for Moment {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.run_dir);
    }
}

static RUN_DIRS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Loads the moment `date` (a folder under tests/replay).
pub(super) fn load(date: &str) -> Moment {
    // a moment of another run lives in its own folder (`live-<run>/<date>`) with its own base plan
    let base = date.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut plan = read_json(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("replay")
            .join(base)
            .join("plan_base.json"),
    );
    let diff = read_json(&fixture(date, "plan.json"));
    if let (Some(p), Some(set)) = (plan.as_object_mut(), diff["set"].as_object()) {
        for (k, v) in set {
            p.insert(k.clone(), v.clone());
        }
        for k in strings(&diff, "remove") {
            p.remove(&k);
        }
    }
    let snap = read_json(&fixture(date, "snapshot.json"));
    let now = snap["game_hour"].as_i64().expect("snapshot game_hour");
    let states = read_json(&fixture(date, "states.json"));
    let tag = snap["player"]
        .as_str()
        .or_else(|| states["tag"].as_str())
        .unwrap_or_default()
        .to_string();
    let reads: Vec<(String, Value, Value)> = std::fs::read_to_string(fixture(date, "bodies.jsonl"))
        .expect("bodies.jsonl")
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|r| {
            (
                text(&r["tool"]).to_string(),
                r["args"].clone(),
                r["body"].clone(),
            )
        })
        .collect();
    let routes: HashMap<String, bool> = read_json(&fixture(date, "routes.json"))
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v["backend"] == json!("inprocess")))
                .collect()
        })
        .unwrap_or_default();
    let mut state = State::default();
    state.restore(&read_json(&fixture(date, "memory.json")), now);
    if let Some(phase) = snap["phase"].as_str() {
        state.strategy.phase = Some((phase.to_string(), now));
    }
    let plan = strategy_overrides(&state, &plan).unwrap_or(plan);
    state.war_active = snap["wars"]["at_war"] == json!(true);
    state.clock = now;
    // the monitor's open issues, read the way the executor reads them (RUN/issues_open.json)
    let run_dir = std::env::temp_dir().join(format!(
        "hoi4-replay-{date}-{}-{}",
        std::process::id(),
        RUN_DIRS.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&run_dir).expect("replay run dir");
    std::fs::copy(
        fixture(date, "issues_open.json"),
        run_dir.join("issues_open.json"),
    )
    .expect("issues_open.json");
    state.issues.set_run_dir(&run_dir);
    state.issues.refresh();
    // an obliged issue's deadline runs from when the monitor first saw it: one already past its
    // deadline at the moment is due now
    let open = state.issues.open.clone();
    for issue in &open {
        if let Some(seen) = issue["first_seen"].as_str().and_then(seen_hour) {
            state.oblige.first_seen(&plan, issue, seen.min(now));
        }
    }
    let mut tools = ReplayTools {
        reads,
        tag,
        states,
        snap: snap.clone(),
        acts: RefCell::new(Vec::new()),
        routes,
        input: RefCell::new(Vec::new()),
        unrecorded: RefCell::new(Vec::new()),
        fill: std::cell::Cell::new(false),
        refuse: RefCell::new(HashMap::new()),
        answered: RefCell::new(Vec::new()),
        answers: RefCell::new(HashMap::new()),
        live: RefCell::new(HashMap::new()),
        contract: RefCell::new(Vec::new()),
        as_live: std::cell::Cell::new(false),
        game: RefCell::new(None),
    };
    // the division list (`hoi4_supply {"summary": false}` rows `id`, `army`, `state_id`), one
    // row per division of each army where the snapshot puts it, when the moment recorded none:
    // the detachments (F26) are sized from it
    if !tools
        .reads
        .iter()
        .any(|(t, a, _)| t == "hoi4_supply" && a["summary"] == json!(false))
    {
        let mut rows = Vec::new();
        for a in list(&tools.snap["land"], "armies") {
            let name = text(&a["army"]);
            let mut k = 0;
            for (st, n) in a["states"].as_object().into_iter().flatten() {
                for _ in 0..n.as_i64().unwrap_or(0) {
                    k += 1;
                    rows.push(json!({"id": format!("{name}#{k}"), "army": name,
                        "state_id": st.parse::<i64>().unwrap_or(0), "template": "inf"}));
                }
            }
        }
        tools.reads.push((
            "hoi4_supply".into(),
            json!({"summary": false}),
            json!({"divisions": rows}),
        ));
    }
    // a province graph from the states' positions when the moment recorded none (a move of
    // named divisions needs a province: F29)
    if !tools
        .reads
        .iter()
        .any(|(t, _, _)| t == "hoi4_province_graph")
    {
        let g = graph_of(&tools.states);
        tools
            .reads
            .push(("hoi4_province_graph".into(), json!({}), g));
    }
    // the run's own order answers, refusals included, when the moment recorded them
    if let Ok(raw) = std::fs::read_to_string(fixture(date, "answers.json")) {
        let rec: Value = serde_json::from_str(&raw).expect("answers.json");
        let mut live: HashMap<String, Vec<std::result::Result<Value, Error>>> = HashMap::new();
        for (tool, armies) in rec.as_object().into_iter().flatten() {
            for (army, rows) in armies.as_object().into_iter().flatten() {
                let q = live.entry(format!("{tool}|{army}")).or_default();
                for r in rows.as_array().into_iter().flatten() {
                    q.push(match r.get("error") {
                        Some(e) => Err(Error::new(
                            // a test fixture's code, kept for the run
                            Box::leak(text(&e["code"]).to_string().into_boxed_str()),
                            text(&e["message"]),
                        )),
                        None => Ok(r.clone()),
                    });
                }
            }
        }
        *tools.live.borrow_mut() = live;
    }
    Moment {
        state,
        plan,
        tools,
        now,
        snap,
        run_dir,
        marks: Vec::new(),
    }
}

/// A province graph shaped as `hoi4_province_graph` answers it, from the moment's state
/// positions (`states.json` x, z): one province per state (id state x 10 + 1), bordering the
/// states nearer than 1.5 times the median nearest-neighbour distance. Synthetic: the replay
/// recorded no graph.
fn graph_of(states: &Value) -> Value {
    let pos: Vec<(i64, f64, f64)> = list(states, "states")
        .iter()
        .filter_map(|r| Some((r["state_id"].as_i64()?, r["x"].as_f64()?, r["z"].as_f64()?)))
        .collect();
    let d = |a: &(i64, f64, f64), b: &(i64, f64, f64)| (a.1 - b.1).hypot(a.2 - b.2);
    let mut nearest: Vec<f64> = pos
        .iter()
        .map(|a| {
            pos.iter()
                .filter(|b| b.0 != a.0)
                .map(|b| d(a, b))
                .fold(f64::MAX, f64::min)
        })
        .collect();
    nearest.sort_by(f64::total_cmp);
    let reach = 1.5 * nearest[nearest.len() / 2];
    let rows: Vec<Value> = pos
        .iter()
        .map(|a| {
            let borders: Vec<Value> = pos
                .iter()
                .filter(|b| b.0 != a.0 && d(a, b) <= reach)
                .map(|b| json!({"province": b.0 * 10 + 1, "river_share": 0.0, "special": []}))
                .collect();
            json!({"province": a.0 * 10 + 1, "state_id": a.0, "terrain": "plains",
                "borders": borders})
        })
        .collect();
    json!({"provinces": rows})
}

/// "1939.09.09.14" -> its game hour.
fn seen_hour(date: &str) -> Option<GameHour> {
    let hour: GameHour = date
        .split('.')
        .nth(3)
        .and_then(|h| h.parse().ok())
        .unwrap_or(0);
    date_hour(date).map(|d| d + hour)
}

impl Moment {
    /// The war-first block's ticks over `hours` game hours from the moment, one every `every`
    /// hours: the operations' ownership, the monitor-issue lanes (idle capacity, the obliged
    /// duties) and the war-first steps, as `tick` runs them at war. Returns the lines acted
    /// and the errors met.
    pub(super) fn run(&mut self, hours: GameHour, every: GameHour) -> (Vec<String>, Vec<String>) {
        let mut lines = Vec::new();
        let mut errors = Vec::new();
        let owners = issue_owners(&self.plan, true);
        let metered = Metered { inner: &self.tools };
        let mut at = self.now;
        while at <= self.now + hours {
            self.state.clock = at;
            self.state.sched.tick_turned.clear();
            plan_operation::refresh(&mut self.state, &metered, &self.plan, at);
            let first = self.tools.acts.borrow().len();
            match issue_lanes(&mut self.state, &metered, &self.plan, "l", at, &owners) {
                Ok(Some(l)) => lines.push(format!("{at} issue: {l}")),
                Ok(None) => {}
                Err(e) => errors.push(format!("{at} issue: {}: {}", e.code, e.message)),
            }
            self.marks.push((at, first, self.tools.acts.borrow().len()));
            match war_first_steps(&mut self.state, &metered, &self.plan, "l", at) {
                Ok(Some(l)) => lines.push(format!("{at} war: {l}")),
                Ok(None) => {}
                Err(e) => errors.push(format!("{at} war: {}: {}", e.code, e.message)),
            }
            at += every.max(1);
        }
        (lines, errors)
    }

    /// The whole tick (events first, then the strategy, the war and the lanes) over `hours` game
    /// hours from the moment, one every `every` hours. Returns what each tick said and the errors.
    pub(super) fn ticks(&mut self, hours: GameHour, every: GameHour) -> (Vec<String>, Vec<String>) {
        let mut lines = Vec::new();
        let mut errors = Vec::new();
        let mut at = self.now;
        self.tools.fill.set(true);
        while at <= self.now + hours {
            let first = self.tools.acts.borrow().len();
            if let Some(g) = self.tools.game.borrow_mut().as_mut() {
                g.advance(at);
            }
            match tick(&mut self.state, &self.tools, &self.plan, "l", at) {
                Ok(t) => lines.push(format!("{at} {t:?}")),
                Err(e) => errors.push(format!("{at}: {}: {}", e.code, e.message)),
            }
            // the responsive game: what the run loop would have sent the player
            if self.tools.game.borrow().is_some() {
                let sent = deliver_wakes(&mut self.state);
                if let Some(g) = self.tools.game.borrow_mut().as_mut() {
                    g.delivered.extend(sent);
                }
            }
            self.marks.push((at, first, self.tools.acts.borrow().len()));
            at += every.max(1);
        }
        // D12: an order the server refuses for its arguments fails every gate
        let refused = self.tools.contract.borrow();
        assert!(
            refused.is_empty(),
            "orders the server's argument rules refuse (arg_check):\n{}",
            refused.join("\n")
        );
        (lines, errors)
    }

    /// Turns the responsive game on (plan_replay_game), built from the reads as they stand.
    pub(super) fn game_on(&mut self) {
        let g = super::plan_replay_game::Game::from_reads(&self.tools, &self.plan, self.now);
        *self.tools.game.borrow_mut() = Some(g);
    }

    /// The responsive game (panics when it is off).
    pub(super) fn game(&self) -> std::cell::RefMut<'_, super::plan_replay_game::Game> {
        std::cell::RefMut::map(self.tools.game.borrow_mut(), |g| {
            g.as_mut()
                .expect("the responsive game is off (Moment::game_on)")
        })
    }

    /// RUN/issue_outcomes.jsonl rows written so far.
    pub(super) fn outcomes(&self) -> Vec<Value> {
        std::fs::read_to_string(self.run_dir.join("issue_outcomes.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// The orders sent (tool, args), for a failure message.
    pub(super) fn acts_said(&self) -> String {
        self.tools
            .acts
            .borrow()
            .iter()
            .map(|(n, a)| format!("{n} {a}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The armies standing in `state_id` or beside it (`near`), by the snapshot's land rows.
pub(super) fn armies_in(snap: &Value, states: &[i64]) -> Vec<String> {
    list(&snap["land"], "armies")
        .iter()
        .filter(|a| {
            a["states"].as_object().is_some_and(|m| {
                m.keys()
                    .any(|k| k.parse::<i64>().is_ok_and(|s| states.contains(&s)))
            })
        })
        .map(|a| text(&a["army"]).to_string())
        .collect()
}

/// The own states a land order covers: a front's, a move's, an offensive's or an attack's
/// state, an area defence's states.
pub(super) fn covered(name: &str, a: &Value) -> Vec<i64> {
    match name {
        "hoi4_army_front" | "hoi4_army_move" | "hoi4_army_attack" | "hoi4_army_offensive" => {
            a["state_id"].as_i64().into_iter().collect()
        }
        "hoi4_army_area_defense" => list(a, "states").iter().filter_map(Value::as_i64).collect(),
        _ => Vec::new(),
    }
}

/// A land order (a front, a move, an offensive, an area defence) on `state_id`.
pub(super) fn land_order_on(m: &Moment, state_id: i64) -> Vec<(String, Value)> {
    m.tools
        .acts
        .borrow()
        .iter()
        .filter(|(n, a)| covered(n, a).contains(&state_id))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The harness itself: each moment loads, its plan is the run's (war-first, land orders off
    /// in the war phases), the issues fold to the monitor's open set and the reads answer.
    #[test]
    fn every_moment_loads_with_the_runs_plan_issues_and_reads() {
        for (date, phase, issue) in [
            (
                "1939.09.09.14",
                "P2_poland",
                "threatened_state_undefended:763",
            ),
            ("1939.09.18.04", "P2_poland", "own_state_enemy_held:763"),
            ("1939.10.09.10", "P3_west_hold", "own_state_enemy_held:188"),
            ("1939.11.30.10", "P3_west_hold", "losing_exchange:FRA"),
            ("1940.03.14.21", "P3_west_hold", "losing_exchange:FRA"),
        ] {
            let m = load(date);
            assert_eq!(m.snap["phase"], json!(phase), "{date}");
            assert!(m.plan["war"]["first"].is_null(), "{date}: war-first");
            assert!(!land_orders(&m.plan), "{date}: land orders off in {phase}");
            assert!(
                m.state.issues.open.iter().any(|i| i["key"] == json!(issue)),
                "{date}: {issue} open"
            );
            assert!(m.tools.call("hoi4_wars", &json!({})).is_ok(), "{date}");
            assert!(m
                .tools
                .call("hoi4_armies", &json!({"threat": false}))
                .is_ok());
            let own = m
                .tools
                .call("hoi4_states", &json!({"query": "GER"}))
                .unwrap();
            assert!(list(&own, "states").len() > 30, "{date}");
        }
    }
}

/// The diagnostic: what the executor does at REPLAY_DATE (default 1939.09.09.14) over two game
/// days: lines, errors, orders, reads with no recorded answer, issue outcomes, ownership.
/// `cargo test --lib -- replay_diagnostic --ignored --nocapture`
#[test]
#[ignore = "diagnostic: prints a moment's decisions"]
fn replay_diagnostic() {
    let date = std::env::var("REPLAY_DATE").unwrap_or_else(|_| "1939.09.09.14".into());
    let mut m = load(&date);
    let (lines, errors) = m.run(49, 6);
    eprintln!("LINES:\n{}", lines.join("\n"));
    eprintln!("ERRORS:\n{}", errors.join("\n"));
    eprintln!("ACTS:\n{}", m.acts_said());
    let unrecorded: std::collections::BTreeSet<String> =
        m.tools.unrecorded.borrow().iter().cloned().collect();
    eprintln!("UNRECORDED: {unrecorded:?}");
    for o in m.outcomes() {
        eprintln!("OUTCOME {o}");
    }
    eprintln!("OWNED: {:?}", m.state.op_owned);
}

/// The gate's assertions (GATE.md T1, T2, T3, T6) over two game days from each moment.
#[cfg(test)]
mod gate {
    use super::*;

    /// Two game days and one tick, a tick every six game hours.
    const WINDOW: GameHour = 2 * DAY + 1;
    const EVERY: GameHour = 6;

    fn obliged_acted(m: &Moment, id: &str) -> Vec<Value> {
        m.outcomes()
            .into_iter()
            .filter(|o| {
                o["id"] == json!(id)
                    && text(&o["outcome"]).starts_with("obliged:")
                    && text(&o["reason"]).starts_with("acted")
            })
            .collect()
    }

    /// T1, 1939.09.09.14: Königsberg (763) threatened and undefended (I0215), Armee Nord, the
    /// only army in East Prussia, executing into Poland under op_poland. Within two game days a
    /// land order targets 763 (a front or a move, by a free army or one op_poland releases) and
    /// an air mission covers it. On 032ee3e7: a player wake only.
    #[test]
    fn t1_a_threatened_undefended_own_state_gets_a_land_order_and_air_within_two_days() {
        let (m, lines, _) = ticks_filled(
            "1939.09.09.14",
            // (the live grouping: group_states as the plan says, 8 by default; GATES AUDIT 10 Dec)
            &|_m| {},
            WINDOW,
            EVERY,
        );
        let land = land_order_on(&m, 763);
        assert!(
            !land.is_empty(),
            "no land order on 763:\n{}\n{}",
            lines.join("\n"),
            m.acts_said()
        );
        let air = m.tools.sent("hoi4_air_mission");
        assert!(
            air.iter().any(|a| a["state_id"] == json!(763)),
            "no air mission over 763:\n{:?}\n{}\n{}",
            m.outcomes(),
            lines.join("\n"),
            m.acts_said()
        );
        assert!(!obliged_acted(&m, "I0215").is_empty(), "{:?}", m.outcomes());
    }

    /// T2, 1939.09.18.04: Memel (188, I0236) and Königsberg (763, I0248) held by France. An
    /// ATTACKING order goes to each within two game days (redesign A, coordinator 23:00: a
    /// detachment's move into it, or a front, an offensive into it and the execute; never a
    /// front and an execute alone, F22); the obliged answer is an executor act, not a player
    /// wake.
    #[test]
    fn t2_enemy_held_own_states_get_an_attacking_order() {
        let mut m = load("1939.09.18.04");
        // (the live grouping: group_states as the plan says, 8 by default; GATES AUDIT 10 Dec)
        let (lines, _) = m.ticks(WINDOW, EVERY);
        for (state_id, id) in [(188, "I0236"), (763, "I0248")] {
            let moves = m
                .tools
                .sent("hoi4_army_move")
                .into_iter()
                .filter(|a| a["state_id"] == json!(state_id))
                .count();
            let offensives: Vec<Value> = m
                .tools
                .sent("hoi4_army_offensive")
                .into_iter()
                .filter(|a| a["state_id"] == json!(state_id))
                .collect();
            assert!(
                moves + offensives.len() > 0,
                "no attacking order on {state_id}:\n{}\n{}",
                lines.join("\n"),
                m.acts_said()
            );
            for o in &offensives {
                assert!(
                    m.tools
                        .sent("hoi4_army_plan")
                        .iter()
                        .any(|a| a["execute"] == json!(true) && a["army"] == o["army"]),
                    "no execute after the offensive {o}:\n{}",
                    m.acts_said()
                );
            }
            let acted = obliged_acted(&m, id);
            assert!(!acted.is_empty(), "{id}: {:?}", m.outcomes());
            assert!(acted
                .iter()
                .all(|o| o["outcome"] != json!("obliged:player")));
        }
    }

    /// T3, 1939.10.09.10: Poland capitulated, op_lowlands and op_france prepare (Heeresgruppe
    /// Ost to the west) while 188 and 763 are held. No prepare order moves the eastern group
    /// west in the window (the operation yields to the duty) and own soil gets a land order.
    #[test]
    fn t3_a_preparing_operation_yields_to_enemy_held_own_soil() {
        let mut m = load("1939.10.09.10");
        let east: Vec<String> = list(&m.plan, "army_group")
            .iter()
            .filter(|g| text(&g["id"]) == "ag_ost")
            .flat_map(|g| strings(g, "armies"))
            .chain(["Heeresgruppe Ost".to_string()])
            .collect();
        let (lines, _) = m.ticks(WINDOW, EVERY);
        let soil = [188_i64, 763, 5, 97];
        let west: Vec<String> = m
            .tools
            .acts
            .borrow()
            .iter()
            .filter(|(n, a)| {
                matches!(
                    n.as_str(),
                    "hoi4_army_move" | "hoi4_army_front" | "hoi4_army_offensive"
                ) && east.iter().any(|e| e == text(&a["army"]))
                    && !a["state_id"].as_i64().is_some_and(|s| soil.contains(&s))
            })
            .map(|(n, a)| format!("{n} {a}"))
            .collect();
        assert!(west.is_empty(), "the eastern group was moved: {west:?}");
        assert!(
            !land_order_on(&m, 188).is_empty() || !land_order_on(&m, 763).is_empty(),
            "no land order on 188 or 763:\n{}\n{}",
            lines.join("\n"),
            m.acts_said()
        );
    }

    /// The armies of the moment's roster (hoi4_armies).
    fn roster(m: &Moment) -> Vec<String> {
        let r = m
            .tools
            .call("hoi4_armies", &json!({"threat": false}))
            .unwrap_or_default();
        list(&r, "armies")
            .iter()
            .map(|a| text(&a["army"]).to_string())
            .collect()
    }

    /// T6, 1939.11.30.10: losing_exchange:FRA (I0397) while we only defend (no battle of ours
    /// attacks): no stop goes to "FRA" or to any name that is not an army of ours.
    #[test]
    fn t6_a_losing_exchange_never_stops_a_country_tag() {
        let mut m = load("1939.11.30.10");
        m.run(WINDOW, EVERY);
        let armies = roster(&m);
        for a in m.tools.sent("hoi4_army_plan") {
            assert!(
                armies.iter().any(|x| x == text(&a["army"])),
                "hoi4_army_plan to {}: not an army of ours",
                a["army"]
            );
        }
    }

    /// T6, 1940.03.14.21: losing_exchange:FRA (I0397) recurred while our attack on Brandenburg
    /// (state 64, province 6487) runs: the stop goes to the own army fighting there, read from
    /// the battle, not to "FRA".
    #[test]
    fn t6_a_losing_exchange_stops_the_army_attacking_in_the_battle() {
        let mut m = load("1940.03.14.21");
        let in_64 = armies_in(&m.snap, &[64]);
        assert!(!in_64.is_empty());
        let (lines, _) = m.run(WINDOW, EVERY);
        let stops: Vec<Value> = m
            .tools
            .sent("hoi4_army_plan")
            .into_iter()
            .filter(|a| a["execute"] == json!(false))
            .collect();
        assert!(
            stops
                .iter()
                .any(|a| in_64.iter().any(|x| x == text(&a["army"]))),
            "no stop to an army in 64 ({in_64:?}):\n{}\n{}",
            lines.join("\n"),
            m.acts_said()
        );
        assert!(stops.iter().all(|a| a["army"] != json!("FRA")));
    }

    /// The orders sent to an army or naming a state, as "tool args" lines; and every refusal the
    /// executor met for an order an operation owns (`owned_by_operation`), wherever it said it.
    fn owned_refusals(m: &Moment, lines: &[String], errors: &[String]) -> Vec<String> {
        lines
            .iter()
            .chain(errors.iter())
            .cloned()
            .chain(m.outcomes().iter().map(|o| text(&o["reason"]).to_string()))
            .chain(m.state.sched.more.iter().cloned())
            .filter(|l| l.contains("owned_by_operation"))
            .collect()
    }

    /// The own states the snapshot lists as threatened and undefended (hoi4_wars).
    fn undefended(snap: &Value) -> Vec<i64> {
        list(&snap["wars"], "threatened")
            .iter()
            .filter(|r| r["defended"] == json!(false))
            .filter_map(|r| r["state"].as_i64())
            .collect()
    }

    /// T4, 1939.12.08.13: nine own states threatened and undefended (9 threatened_state_undefended
    /// issues), five held by the enemy (5, 66, 68 by POL; 188, 763 overseas). Within two game days
    /// each of the nine gets a land order (a covering army) and 5, 66 and 68 an attacking order.
    #[test]
    fn t4_every_threatened_undefended_state_is_covered_and_held_states_get_attacking_orders() {
        let mut m = load("1939.12.08.13");
        // (the live grouping: group_states as the plan says, 8 by default; GATES AUDIT 10 Dec)
        // the ration and the urgency at the hour the duties act (the choice window is T14's)
        m.plan["obliged"]["choice_hours"] = json!(0);
        let open = undefended(&m.snap);
        assert_eq!(open.len(), 9, "{open:?}");
        let (lines, errors) = m.ticks(WINDOW, EVERY);
        let uncovered: Vec<i64> = open
            .iter()
            .copied()
            .filter(|s| land_order_on(&m, *s).is_empty())
            .collect();
        assert!(
            uncovered.is_empty(),
            "no covering army for {uncovered:?}:\n{}\n{}\n{}",
            lines.join("\n"),
            errors.join("\n"),
            m.acts_said()
        );
        // GATES AUDIT (coordinator 9, 10 Dec: the live setup, group_states 8, not 1): one order
        // covers a group of up to group_states states, so the covering armies are at least the
        // groups the nine need, never one army for everything
        let per_group = plan_oblige::group_states(&m.plan).max(1);
        let mut armies: Vec<String> = open
            .iter()
            .filter_map(|s| {
                land_order_on(&m, *s)
                    .first()
                    .map(|(_, a)| text(&a["army"]).to_string())
            })
            .collect();
        armies.sort();
        armies.dedup();
        assert!(
            armies.len() >= open.len().div_ceil(per_group) && armies.len() > 1,
            "{armies:?} for {} states, {per_group} a group",
            open.len()
        );
        // the held states: an attacking order each (redesign A: a move into it, or an
        // offensive into it after a front), those on or beside the capital's land (66, 68)
        // before the East Prussian enclave (188, 763, 5: no own neighbour on the capital's land
        // in hoi4_wars); all own-soil orders of a tick are one input sequence (coordinator
        // 23:00: several states in one sequence)
        let acts = m.tools.acts.borrow();
        let first: Vec<(usize, i64)> = [68_i64, 66, 188, 763, 5]
            .iter()
            .map(|s| {
                let at = acts.iter().position(|(n, a)| {
                    (n == "hoi4_army_move" || n == "hoi4_army_offensive")
                        && a["state_id"] == json!(s)
                });
                (at.unwrap_or(usize::MAX), *s)
            })
            .collect();
        assert!(
            first.iter().all(|(i, _)| *i < usize::MAX)
                && first[..2]
                    .iter()
                    .all(|(i, _)| first[2..].iter().all(|(j, _)| i < j)),
            "attacking orders (index, state) {first:?}:\n{}\n{}",
            lines.join("\n"),
            m.acts_said()
        );
    }

    /// T5, 1940.03.07.12: Brandenburg (64) held by Poland while op_eastprussia executes and owns
    /// its armies. The answer for 64 comes from an army outside the operation, or from one the
    /// duty released from it; no order goes to an army the operation still owns (none is refused
    /// as owned_by_operation).
    #[test]
    fn t5_own_soil_is_answered_by_free_or_released_armies_never_by_owned_ones() {
        let mut m = load("1940.03.07.12");
        // (the live grouping: group_states as the plan says, 8 by default; GATES AUDIT 10 Dec)
        // the ration and the urgency at the hour the duties act (the choice window is T14's)
        m.plan["obliged"]["choice_hours"] = json!(0);
        // the operation keeps its armies (the plan holds it): since round 5 the abort rule
        // releases an unheld one whose home states stay held (T17); this test is the release
        // through the duty itself
        for op in m.plan["operations"].as_array_mut().unwrap() {
            if op["id"] == json!("op_eastprussia") {
                op["hold"] = json!(true);
            }
        }
        let now = m.now;
        plan_operation::refresh(&mut m.state, &m.tools, &m.plan, now);
        let owned: Vec<String> = m
            .state
            .op_owned
            .iter()
            .filter(|(_, op)| op.as_str() == "op_eastprussia")
            .map(|(a, _)| a.clone())
            .collect();
        assert!(!owned.is_empty(), "op_eastprussia owns no army");
        let (lines, errors) = m.ticks(WINDOW, EVERY);
        // the duty's own orders, as its outcome names them ("<kind> <army> -> 64: ..."; the
        // operation's own offensive through 64 with its own army is its attack, not the duty's)
        let duty_armies: HashSet<String> = m
            .outcomes()
            .iter()
            .filter_map(|o| o["reason"].as_str())
            .flat_map(|r| r.split("; ").map(str::to_string).collect::<Vec<_>>())
            .filter_map(|part| {
                let (head, _) = part.split_once(" -> 64:")?;
                let army = head.rsplit_once(": ").map_or(head, |(_, a)| a);
                let army = army.split_once(' ').map(|(_, a)| a)?;
                Some(army.to_string())
            })
            .collect();
        let on_64: Vec<(String, Value)> = land_order_on(&m, 64)
            .into_iter()
            .filter(|(_, a)| duty_armies.contains(text(&a["army"])))
            .collect();
        assert!(
            !on_64.is_empty(),
            "no land order on 64 (owned by the operation: {owned:?}):\n{}\n{}\n{}",
            lines.join("\n"),
            errors.join("\n"),
            m.acts_said()
        );
        for (n, a) in &on_64 {
            let army = text(&a["army"]);
            assert!(
                !owned.iter().any(|o| o == army) || m.state.oblige.released.contains_key(army),
                "{army}: owned by op_eastprussia and not released ({n} {a})\n{}\n{}",
                lines.join("\n"),
                m.acts_said()
            );
        }
        let refused = owned_refusals(&m, &lines, &errors);
        assert!(refused.is_empty(), "{refused:#?}");
        // the capital's own state (64, seen last of ten held states) has the first own-soil
        // order of the first tick (by the input or by the game's own command: its detachment's
        // move went in process in the run)
        let first = m.marks.first().copied().expect("a tick");
        let acts = m.tools.acts.borrow();
        let held: Vec<i64> = m
            .state
            .issues
            .open
            .iter()
            .filter_map(|i| text(&i["key"]).strip_prefix("own_state_enemy_held:"))
            .filter_map(|s| s.parse().ok())
            .collect();
        let soil_first = acts[first.1..first.2]
            .iter()
            .find(|(n, a)| covered(n, a).iter().any(|s| held.contains(s)))
            .and_then(|(_, a)| a["state_id"].as_i64());
        assert_eq!(soil_first, Some(64), "{}", m.acts_said());
        assert_eq!(first.0, m.now);
    }

    /// T9, 1940.08.02.05 and 1940.10.08.24: the idle-capacity table (plan_run's
    /// idle_capacity_is_used_at_once_by_its_own_lane) over the moment's own issue rows and the
    /// run's own plan, with the war-first lanes the run had (`lanes(plan, true)`): each row is
    /// answered at once by its lane, never "no lane", never obliged.
    #[test]
    fn t9_idle_capacity_finds_its_lane_among_the_runs_war_first_lanes() {
        fn spend(
            _: &mut State,
            _: &dyn Tools,
            _: &Value,
            _: &str,
            _: GameHour,
        ) -> Result<Option<String>> {
            Ok(Some("spent".into()))
        }
        let table: [(&str, &str, &str); 13] = [
            ("1940.08.02.05", "experience_unspent:air", "officer_corps"),
            ("1940.08.02.05", "political_power_unspent", "politics"),
            ("1940.08.02.05", "command_power_at_cap", "seams"),
            ("1940.08.02.05", "doctrine_affordable", "extras"),
            (
                "1940.08.02.05",
                "lane_wait_outlived:air_wings_without_mission",
                "air_plan",
            ),
            ("1940.08.02.05", "deployment_ready", "training"),
            ("1940.08.02.05", "mio_traits", "mio"),
            ("1940.10.08.24", "decisions_available", "decisions"),
            (
                "1940.10.08.24",
                "outdated_equipment_in_production",
                "naval_queue",
            ),
            ("1940.10.08.24", "import_above_need:oil", "trade"),
            (
                "1940.10.08.24",
                "no_crypto_is_being_decrypted",
                "intelligence",
            ),
            (
                "1940.10.08.24",
                "missing_equipment_production",
                "production",
            ),
            (
                "1940.10.08.24",
                "lane_wait_outlived:political_power_unspent",
                "politics",
            ),
        ];
        let mut missing_rows = Vec::new();
        for date in ["1940.08.02.05", "1940.10.08.24"] {
            let m = load(date);
            assert!(
                m.plan["war"]["first"].is_null() && m.state.war_active,
                "{date}"
            );
            let real = lanes(&m.plan, true);
            let stubs: Vec<Lane> = real.iter().map(|(n, _)| (*n, spend as Step)).collect();
            // every idling row of the moment: a lane of the run's war-first pass answers it
            let idle: Vec<Value> = m
                .state
                .issues
                .open
                .iter()
                .filter(|i| plan_oblige::is_idle(i, true))
                .cloned()
                .collect();
            for (snap, key, want) in table.iter().filter(|(d, _, _)| *d == date) {
                assert!(
                    real.iter().any(|(n, _)| n == want),
                    "{snap} {key}: no lane {want}"
                );
                // the moment's own row, else the other moment's, else (open in the run's issues
                // at neither moment) the table's row as the unit test builds it
                let other = if date == "1940.08.02.05" {
                    "1940.10.08.24"
                } else {
                    "1940.08.02.05"
                };
                let found = idle
                    .iter()
                    .find(|i| i["key"] == json!(key))
                    .cloned()
                    .or_else(|| {
                        load(other)
                            .state
                            .issues
                            .open
                            .iter()
                            .find(|i| i["key"] == json!(key) && plan_oblige::is_idle(i, true))
                            .cloned()
                    });
                let issue = &found.unwrap_or_else(|| {
                    missing_rows.push(format!("{snap} {key}"));
                    json!({"id": "T", "key": key, "lane": table_lane(key), "severity": "high",
                        "class": "idling", "state": "open"})
                });
                assert_eq!(
                    plan_issues::executor_lane(text(&issue["lane"])),
                    *want,
                    "{snap} {key}"
                );
                let mut state = State {
                    war_active: true,
                    ..Default::default()
                };
                state.oblige.at_war = true;
                let line = idle_capacity(
                    &mut state,
                    &m.tools,
                    &m.plan,
                    "l",
                    m.now,
                    &stubs,
                    std::slice::from_ref(issue),
                )
                .map_err(|e| e.to_string())
                .unwrap();
                assert!(line.is_some(), "{snap} {key}: not answered");
                assert!(state
                    .oblige
                    .due(&m.plan, std::slice::from_ref(issue), m.now + 30 * DAY)
                    .is_empty());
            }
            // no idling row of the moment is left without a lane of the run's war-first tick,
            // except an alert the executor itself hands to the player (no step owns it)
            let owners = issue_owners(&m.plan, true);
            let lost: Vec<String> = idle
                .iter()
                .filter(|i| idle_lane(i, &m.state.issues.open, &owners).is_none())
                .filter(|i| {
                    let lane = plan_issues::executor_lane(text(&i["lane"]));
                    // the war's idle rows have their war-block step (round 4: they had none)
                    lane != "alerts" || plan_manage::alert_step(&plan_oblige::class_of(i)).is_some()
                })
                .map(|i| format!("{} ({})", text(&i["key"]), text(&i["lane"])))
                .collect();
            assert!(
                lost.is_empty(),
                "{date}: idle rows without a lane: {lost:#?}"
            );
        }
        // the one row the fold of the run's issues has open at neither moment (it ran as the
        // table's own row above)
        assert_eq!(
            missing_rows,
            ["1940.08.02.05 lane_wait_outlived:air_wings_without_mission"],
            "table rows not open in the run's issues"
        );
    }

    /// T12 for a plan without the `operations` key (round 4): the run's operation steps of the
    /// moment are forgotten after a tick, none reads as executing or preparing, and no army is
    /// owned by an operation.
    #[test]
    fn t12_a_plan_without_operations_keeps_no_operation_state() {
        let mut m = load("1940.08.02.05");
        if let Some(p) = m.plan.as_object_mut() {
            p.remove("operations");
        }
        let held: Vec<String> = m
            .state
            .done
            .keys()
            .filter(|k| k.starts_with("op:") && k.split(':').count() >= 3)
            .cloned()
            .collect();
        assert!(!held.is_empty());
        m.run(EVERY, EVERY);
        let memory = m.state.memory(m.now + EVERY);
        let left: Vec<&String> = memory["done"]
            .as_object()
            .map(|d| d.keys().collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter(|k| k.starts_with("op:") && k.split(':').count() >= 3)
            .collect();
        // the order kinds outside any operation (the stations' ledger) are no operation's
        let left: Vec<&&String> = left
            .iter()
            .filter(|k| !k.starts_with("op:station:"))
            .collect();
        assert!(left.is_empty(), "operation state kept: {left:?}");
        assert!(held.iter().any(|k| k.starts_with("op:station:")));
        assert!(m
            .state
            .done
            .keys()
            .any(|k| k.starts_with("op:station:ledger:")));
        assert!(!plan_operation::executing_any(&m.state));
        assert!(!plan_operation::preparing(&m.state));
        assert!(m
            .state
            .op_owned
            .values()
            .all(|op| op.starts_with("volunteers:")));
    }

    /// The moment's idle issues as the alert pass lists them for the player (item, days open,
    /// todo, owner), longest open first: the idle half of the wake.
    fn idle_rows(m: &Moment) -> Vec<Value> {
        let mut rows: Vec<Value> = m
            .state
            .issues
            .open
            .iter()
            .filter(|i| plan_oblige::is_idle(i, true))
            .map(|i| {
                let days = i["first_seen"]
                    .as_str()
                    .and_then(seen_hour)
                    .map_or(0, |f| (m.now - f) / DAY);
                json!({"item": format!("issue:{}", text(&i["key"])), "days_open": days,
                    "todo": i["text"], "owner": text(&i["lane"]), "source": "monitor"})
            })
            .collect();
        rows.sort_by_key(|r| -r["days_open"].as_i64().unwrap_or(0));
        rows
    }

    /// T7 (round 4, C3): on a war moment the player's wake lists the gameplay duties first, as
    /// structured rows (class, subject, severity, deadline, what the executor did, what it does
    /// by default at the deadline), then the idle items; under the size cap the idle items go
    /// and every duty stays. 1939.12.08.13: five own states held, nine threatened, 40-odd idle
    /// rows. Before round 4 the wake carried the monitor's rows no executor lane owns, longest
    /// open first: no own-soil duty at all (the war lane owns them), so none reached a reader.
    #[test]
    fn t7_the_wake_carries_the_duties_first_and_they_survive_the_cap() {
        let mut m = load("1939.12.08.13");
        // (the live grouping: group_states as the plan says, 8 by default; GATES AUDIT 10 Dec)
        // the choice window whole (D cuts it to the deadline's slack; these issues are old)
        m.plan["obliged"]["deadline_days"] = json!({"high": 400});
        // the old composer's monitor rows: no own-soil duty in them
        let names = issue_owner_names(&m.plan);
        let old = m.state.issues.wake_rows(&names, Some(m.now));
        assert!(
            !old.iter()
                .any(|r| text(&r["item"]).contains("own_state_enemy_held")
                    || text(&r["item"]).contains("threatened_state_undefended")),
            "{old:?}"
        );
        m.run(EVERY, EVERY);
        let idle = idle_rows(&m);
        assert!(idle.len() > 20, "{}", idle.len());
        m.state.oblige.idle_rows = idle.clone();
        let wake = wake_list(&m.state, &m.tools, &m.plan, m.now + EVERY);
        let size: usize = wake.iter().map(|r| r.to_string().len() + 1).sum::<usize>() + 2;
        let highs = wake
            .iter()
            .filter(|r| r["kind"] == json!("duty") && r["severity"] == json!("high"))
            .count();
        // within the cap, unless the high-severity duties alone pass it (they are never cut)
        assert!(
            size <= plan_oblige::WAKE_CAP_BYTES || wake.len() == highs + 1,
            "{size} bytes"
        );
        let all_highs = m
            .state
            .oblige
            .duty_rows(&m.plan, &m.state.issues.open, m.now + EVERY, &Value::Null)
            .iter()
            .filter(|r| r["severity"] == json!("high"))
            .count();
        assert_eq!(highs, all_highs, "a high-severity duty was cut");
        let kinds: Vec<&str> = wake
            .iter()
            .map(|r| r["kind"].as_str().unwrap_or("idle"))
            .collect();
        let first_idle = kinds
            .iter()
            .position(|k| *k != "duty")
            .unwrap_or(kinds.len());
        assert!(
            kinds[first_idle..].iter().all(|k| *k != "duty"),
            "a duty after an idle item: {kinds:?}"
        );
        // every own-soil duty of the moment is in it, structured
        let soil: Vec<&Value> = m
            .state
            .issues
            .open
            .iter()
            .filter(|i| {
                plan_oblige::SOIL_CLASSES
                    .iter()
                    .any(|c| text(&i["key"]).starts_with(c))
            })
            .collect();
        assert_eq!(soil.len(), 14, "five held, nine threatened");
        for i in &soil {
            let row = wake
                .iter()
                .find(|r| r["kind"] == json!("duty") && r["id"] == i["id"])
                .unwrap_or_else(|| panic!("{} not in the wake: {kinds:?}", i["key"]));
            for field in ["class", "subject", "severity", "deadline", "default"] {
                assert!(!row[field].is_null(), "{field} missing: {row}");
            }
            // the default at the deadline is the executor's or the planner's, never a wait on
            // the player (D1)
            assert_ne!(row["default"]["runs"], json!("player"), "{row}");
        }
        // what the executor already did rides with the duty it did it for
        let held66 = wake
            .iter()
            .find(|r| r["kind"] == json!("duty") && r["subject"] == json!("66"))
            .unwrap();
        // D11: the executor's default went out at once (no choice window): the duty took its
        // step and says what was done
        assert_eq!(held66["step"], json!(1), "{held66}");
        assert!(
            text(&held66["done"]["outcome"]).starts_with("acted: own soil 66"),
            "{held66}"
        );
        // the cap took the idle items first, every one of them before any duty
        let cut = wake.last().filter(|r| r["kind"] == json!("cut"));
        assert!(
            cut.is_some_and(|c| c["idle_left_out"].as_u64() == Some(idle.len() as u64)
                || c["duties_left_out"] == json!(0)),
            "{:?}",
            wake.last()
        );
        // with room for everything nothing is cut and the idle items follow in their order
        let all = plan_oblige::compose_wake(
            m.state
                .oblige
                .duty_rows(&m.plan, &m.state.issues.open, m.now, &Value::Null),
            idle.clone(),
            usize::MAX,
        );
        assert!(all.iter().all(|r| r["kind"] != json!("cut")));
        assert_eq!(all.last(), idle.last());
    }

    /// The duties' land orders on `state_id` by tick: (game hour, army).
    fn duty_land_orders(m: &Moment, state_id: i64) -> Vec<(GameHour, String)> {
        let acts = m.tools.acts.borrow();
        m.marks
            .iter()
            .flat_map(|&(at, from, to)| {
                acts[from..to]
                    .iter()
                    .filter(|(n, a)| {
                        n.as_str() != "hoi4_army_offensive" && covered(n, a).contains(&state_id)
                    })
                    .map(move |(_, a)| (at, text(&a["army"]).to_string()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// T14 (D11 DEFAULT-FIRST, coordinator 9, 00:40; replaces D8's offer-then-wait): an
    /// own-soil duty runs its default at once and wakes the player with what was done and the
    /// alternatives (the armies the order invariants allow, nearest first, each with its
    /// `choose`); a recorded choice runs instead of the default; a choice the invariants refuse
    /// leaves the default. 1939.12.08.13, Lower Silesia (66) held. No offer stays waiting.
    #[test]
    fn t14_own_soil_runs_its_default_at_once_and_wakes_with_the_alternatives() {
        let base = || {
            let m = load("1939.12.08.13");
            // (the live grouping: group_states as the plan says, 8 by default; GATES AUDIT 10 Dec)
            m
        };
        let mut m = base();
        m.ticks(0, EVERY);
        let orders = duty_land_orders(&m, 66);
        assert_eq!(orders.first().map(|o| o.0), Some(m.now), "{orders:?}");
        let wake = m
            .state
            .gave_up
            .iter()
            .find(|w| {
                text(&w["reason"]).starts_with("obliged:default:")
                    && text(&w["message"]).contains("own soil 66")
            })
            .unwrap_or_else(|| panic!("no default wake for 66: {:?}", m.state.gave_up));
        let armies: Vec<String> = list(&wake["evidence"], "alternatives")
            .iter()
            .map(|a| text(&a["army"]).to_string())
            .collect();
        assert!(armies.len() >= 2, "{wake}");
        assert!(m.state.oblige.offered.is_empty(), "an offer waits");
        // a recorded choice (not the default): it runs at once and is the only land order there
        let chosen = armies[1].clone();
        let mut m = base();
        m.plan["obliged"]["choices"] = json!({"own_state_enemy_held:66": chosen});
        m.ticks(0, EVERY);
        let on_66 = land_order_on(&m, 66);
        assert!(!on_66.is_empty());
        assert!(
            on_66.iter().all(|(_, a)| text(&a["army"]) == chosen),
            "{on_66:?}"
        );
        // a choice the invariants refuse: the default at once
        let mut m = base();
        m.plan["obliged"]["choices"] = json!({"own_state_enemy_held:66": "No Such Army"});
        m.ticks(0, EVERY);
        let orders = duty_land_orders(&m, 66);
        assert!(
            orders
                .first()
                .is_some_and(|(at, a)| *at == m.now && a != "No Such Army"),
            "{orders:?}"
        );
    }

    /// The run folder's issue_outcomes.jsonl rows, in order.
    fn outcomes_all(dir: &std::path::Path) -> Vec<Value> {
        std::fs::read_to_string(dir.join("issue_outcomes.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// The run folder's issue_outcomes.jsonl rows for issue `id`, in order.
    fn outcomes(dir: &std::path::Path, id: &str) -> Vec<Value> {
        std::fs::read_to_string(dir.join("issue_outcomes.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|r| r["id"] == json!(id))
            .collect()
    }

    /// T15 (round 4, D3): after a step runs, its effect is measured from the next reads and
    /// recorded with the outcome in issue_outcomes.jsonl; at the step's deadline a subject that
    /// did not improve lets the chain's next step run. 1939.12.08.13, Ostmark (68) held:
    /// the recorded reads keep it held, so the retake front is measured `not_improved` (0 -> 0)
    /// and the revision (step 1) runs, never the front again. With reads where the state is
    /// back in own hands the same step is measured `improved`, closed `resolved` (the monitor's
    /// word), and no further step runs. Before round 4 no effect was measured or recorded and
    /// the next step ran whatever the reads said (failed first: no `measured` row).
    #[test]
    fn t15_a_step_that_did_not_improve_its_subject_lets_the_next_step_run() {
        let period = plan_oblige::deadline(&json!({}), "high").unwrap();
        for retaken in [false, true] {
            let mut m = load("1939.12.08.13");
            m.plan["obliged"]["choice_hours"] = json!(0);
            let dir =
                std::env::temp_dir().join(format!("hoi4-t15-{}-{retaken}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::remove_file(dir.join("issue_outcomes.jsonl")).ok();
            m.state.issues.set_run_dir(&dir);
            let id = text(
                &m.state
                    .issues
                    .open
                    .iter()
                    .find(|i| i["key"] == json!("own_state_enemy_held:68"))
                    .unwrap()["id"],
            )
            .to_string();
            // the front on 66 goes in the first day
            m.ticks(DAY, EVERY);
            assert!(!duty_land_orders(&m, 68).is_empty(), "no front on 68");
            if retaken {
                for (tool, _, body) in m.tools.reads.iter_mut() {
                    if tool == "hoi4_wars" {
                        if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                            rows.retain(|r| r["state_id"] != json!(68));
                        }
                    }
                }
            }
            // on to past the step's deadline
            let start = m.now;
            m.now = start + DAY + EVERY;
            m.ticks(period + DAY, EVERY);
            let rows = outcomes(&dir, &id);
            // F33 (b): an order whose effect was absent is sent again once, its cause recorded
            let resent: Vec<String> = outcomes_all(&dir)
                .iter()
                .filter(|r| r["closed"] == json!("effect_absent") && r["cause"].is_string())
                .map(|r| text(&r["subject"]).to_string())
                .collect();
            std::fs::remove_dir_all(&dir).ok();
            let measured: Vec<&Value> = rows
                .iter()
                .filter(|r| r["outcome"] == json!("measured"))
                .collect();
            assert!(!measured.is_empty(), "no measured row: {rows:#?}");
            let first = measured[0];
            assert_eq!(first["step"], json!(0), "{first}");
            assert_eq!(first["responder"], json!("lane:war"), "{first}");
            assert_eq!(first["before"], json!(0.0), "{first}");
            let steps: Vec<&str> = rows
                .iter()
                .filter_map(|r| r["outcome"].as_str())
                .filter(|o| o.starts_with("obliged:"))
                .collect();
            if retaken {
                assert_eq!(first["effect"], json!("improved"), "{first}");
                assert_eq!(first["closed"], json!("resolved"), "{first}");
                // the monitor's row stays open in the replay: the chain holds, no revision
                assert!(
                    first["next"].as_str().unwrap().starts_with("held"),
                    "{first}"
                );
                assert_eq!(steps, ["obliged:lane:war"], "{rows:#?}");
            } else {
                assert_eq!(first["effect"], json!("not_improved"), "{first}");
                assert_eq!(first["after"], json!(0.0), "{first}");
                assert!(first["closed"].is_null(), "{first}");
                assert_eq!(first["next"], json!("step 1 runs"));
                // the measure came at the deadline, then the revision, and no second front
                let at = first["hour"].as_i64().unwrap();
                assert!(at >= first["ran_at"].as_i64().unwrap() + period, "{first}");
                assert_eq!(
                    steps[..2],
                    ["obliged:lane:war", "obliged:revise"],
                    "{rows:#?}"
                );
                // a later own-soil step there sends another army: never the same order again
                // (F33 (b): but once more when its effect was absent, the cause recorded)
                let orders = duty_land_orders(&m, 68);
                let armies: Vec<&str> = orders.iter().map(|(_, a)| a.as_str()).collect();
                let mut unique = armies.clone();
                unique.sort();
                unique.dedup();
                let again = |a: &str| armies.iter().filter(|x| **x == a).count();
                assert!(
                    unique
                        .iter()
                        .all(|a| again(a) == 1
                            || (again(a) == 2 && resent.contains(&format!("{a}:68")))),
                    "{orders:?} resent {resent:?}"
                );
            }
        }
    }

    /// T16 (round 5, step 1; D11): the executor's memory survives a restart. 1939.12.08.13:
    /// the first tick runs the own-soil defaults at once; the server restarts from
    /// plan_state.json: the last outcomes, the armies excluded for an order without effect,
    /// the escalation, the orders issued (the measured rows' text, F27c) and the detachments'
    /// garrisons (F26) are all still there; a rewind restores none of it.
    #[test]
    fn t16_the_executors_memory_survives_a_restart() {
        let base = || {
            let m = load("1939.12.08.13");
            // (the live grouping: group_states as the plan says, 8 by default; GATES AUDIT 10 Dec)
            m
        };
        let mut m = base();
        m.ticks(0, EVERY);
        assert!(
            !m.state.oblige.issued.is_empty(),
            "no order issued in the first tick"
        );
        m.state
            .oblige
            .failed_with
            .insert(68, vec!["Army 2".to_string()]);
        m.state.oblige.escalation.insert(68, 1);
        m.state.oblige.garrison.insert("Army 2#1".into(), vec![68]);
        let restart = m.now + EVERY;
        let saved = m.state.memory(restart);
        let mut r = base();
        r.state.restore(&saved, restart);
        for id in m.state.oblige.last.keys() {
            assert!(r.state.oblige.last.contains_key(id), "last of {id} lost");
        }
        assert_eq!(r.state.oblige.issued, m.state.oblige.issued);
        assert_eq!(r.state.oblige.garrison, m.state.oblige.garrison);
        assert_eq!(r.state.oblige.escalation.get(&68), Some(&1));
        assert_eq!(
            r.state.oblige.failed_with.get(&68),
            Some(&vec!["Army 2".to_string()])
        );
        // a rewind restores none of it
        let mut w = base();
        let mut rewound = saved.clone();
        rewound["game_hour"] = json!(restart + 30 * DAY);
        w.state.restore(&rewound, restart);
        assert!(w.state.oblige.failed_with.is_empty() && w.state.oblige.issued.is_empty());
    }

    /// T17 (round 5, D5, class C2): an operation is aborted BY RULE when its own core states
    /// (the own states it attacks from: its front's and its formations' `own_states`) stay
    /// enemy-held past the high deadline, unless the plan holds it; its armies are released, the
    /// first alternative whose `when` holds starts without a model, and the aborted operation
    /// is not entered again for its `patience` unless a revision says `reenter`. 1940.03.07.12:
    /// op_eastprussia kept ten armies while Pomerania-side home state 62 had been held by POL
    /// since 1939.12 (live1206b faults rows 18-21: its armies answered no own-soil order).
    /// Before round 5 it kept them (failed first: no abort, the armies still owned).
    #[test]
    fn t17_an_operation_whose_home_states_stay_held_is_aborted_by_rule() {
        let id = "op_eastprussia";
        let ops_with = |m: &mut Moment, f: &dyn Fn(&mut Value)| {
            for op in m.plan["operations"].as_array_mut().unwrap() {
                if op["id"] == json!(id) {
                    f(op);
                }
            }
        };
        let mut m = load("1940.03.07.12");
        ops_with(&mut m, &|op| {
            op["alternatives"] = json!([
                {"operation": "op_greece", "when": "date >= 1950.1.1"},
                {"operation": "op_balkans", "when": "date >= 1939.1.1"}
            ]);
        });
        let owned_before = m.state.op_owned.values().filter(|o| *o == id).count();
        m.ticks(WINDOW, EVERY);
        assert!(
            m.state.done.contains_key(&format!("op:{id}:aborted")),
            "not aborted: {:?}",
            m.state.op_notes.get(id)
        );
        // by the rule (its done key; the whole tick's later notes replace the operation's line)
        assert!(m.state.done.contains_key(&plan_operation::abort_key(id)));
        assert!(
            !m.state.op_owned.values().any(|o| o == id),
            "{owned_before} owned before; still: {:?}",
            m.state.op_owned
        );
        // the first alternative whose `when` holds starts; the other does not
        assert!(m.state.done.contains_key("op:op_balkans:prep"));
        assert!(!m.state.done.contains_key("op:op_greece:prep"));
        // no re-entry within its patience: a plan that drops and re-adds it does not prepare it
        m.state
            .done
            .retain(|k, _| !k.starts_with(&format!("op:{id}:")));
        let at = m.now + 3 * DAY;
        plan_operation::refresh(&mut m.state, &m.tools, &m.plan, at);
        assert!(!m.state.done.contains_key(&format!("op:{id}:prep")));
        // a revision that says so lets it in again
        ops_with(&mut m, &|op| op["reenter"] = json!(true));
        plan_operation::refresh(&mut m.state, &m.tools, &m.plan, at + 1);
        assert!(m.state.done.contains_key(&format!("op:{id}:prep")));
        // a held operation is never aborted by the rule
        let mut h = load("1940.03.07.12");
        ops_with(&mut h, &|op| op["hold"] = json!(true));
        h.ticks(WINDOW, EVERY);
        assert!(!h.state.done.contains_key(&format!("op:{id}:aborted")));
    }

    /// WAR-LANE REVIEW H1 (coordinator 9, 10 Dec; REVIEW-WAR-LANE-1210 H1): an operation
    /// aborted by rule before it executed ends: its finish runs (its orders cleared, its end
    /// set), so it is no longer started, owns nothing and orders none of its armies. Before,
    /// `one()` reached the finish only for an executed operation: an aborted one stayed started
    /// for ever, kept sending its prepare orders to armies it no longer owned, held declarations
    /// waiting on it and kept the speed rule at 3.
    #[test]
    fn wl_h1_an_operation_aborted_before_it_executed_ends() {
        let id = "op_eastprussia";
        let mut m = load("1940.03.07.12");
        // (a precondition: here the operation is still preparing, as when the rule fires on an
        // operation that never executed)
        m.state.done.remove(&format!("op:{id}:exec"));
        let executed = m.state.done.contains_key(&format!("op:{id}:exec"));
        m.ticks(WINDOW, EVERY);
        let aborted = m.state.done.contains_key(&format!("op:{id}:aborted"));
        m.ticks(2 * EVERY, EVERY);
        let ended = m.state.done.contains_key(&format!("op:{id}:end"));
        let started = plan_operation::started(&m.state, id);
        assert!(
            !executed && aborted && ended && !started,
            "executed before {executed}; aborted {aborted}; ended {ended}; still started \
             {started}: {:?}",
            m.state.op_notes.get(id)
        );
    }

    /// T18 (round 5, D10): at the first recorded moment with lost home states (1939.10.09.10:
    /// Memel 188 and Königsberg 763 held by the enemy, 2 of 55 own states) a stage request is
    /// raised once, not at every judgement, and its packet lists what failed (the own states
    /// lost, the operations failing or aborted with the executor's note, the goal rows that do
    /// not hold, the measured outcomes). The next loss asks again; the same loss does not. Before
    /// round 5 the stage was due only when goal rows were done (failed first: no request).
    #[test]
    fn t18_lost_home_states_ask_for_a_stage_once_with_what_failed() {
        let mut m = load("1939.10.09.10");
        m.plan["continuous"] = json!({"enabled": true});
        let dir = std::env::temp_dir().join(format!("hoi4-t18-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plan.json");
        std::fs::write(&path, m.plan.to_string()).unwrap();
        m.state.stage.path = Some(path);
        m.state.oblige.measured.insert(
            "I0001".into(),
            json!({"id": "I0001", "effect": "not_improved", "hour": m.now}),
        );
        for k in 0..8 {
            super::super::plan_stage::step(
                &mut m.state,
                &m.tools,
                &m.plan,
                m.now + k * super::super::STRATEGY_EVERY,
            );
        }
        let requests: Vec<Value> = std::fs::read_dir(dir.join("stage"))
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .filter(|e| e.file_name().to_string_lossy().starts_with("request-"))
                    .filter_map(|e| serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok())
                    .collect()
            })
            .unwrap_or_default();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(requests.len(), 1, "{requests:#?}");
        let r = &requests[0];
        assert!(
            text(&r["reason"]).starts_with("own_states_lost"),
            "{}",
            r["reason"]
        );
        let mut lost: Vec<i64> = list(&r["failed"], "own_states_lost")
            .iter()
            .filter_map(Value::as_i64)
            .collect();
        lost.sort();
        assert_eq!(lost, [188, 763]);
        assert_eq!(list(&r["failed"], "measured").len(), 1);
        assert!(r["failed"]["goals_not_done"].is_array());
        assert!(r["failed"]["operations"].is_array());
    }

    /// T19 (round 5, D4 on the executor side): over consecutive recorded moments (1939.11.30 to
    /// 1940.03.22, five days of ticks each, the executor's memory carried over as a restart keeps
    /// it), the executor's own `wake_player` alarms go out on a first appearance, a severity
    /// rise or a worsening only; a standing condition does not wake again, and no first sighting
    /// is dropped. Before round 5 every raise woke the player (failed first: as many wakes out
    /// as raised).
    #[test]
    fn t19_a_standing_condition_does_not_wake_again() {
        let moments = [
            "1939.11.30.10",
            "1939.12.08.13",
            "1940.03.07.12",
            "1940.03.14.21",
            "1940.03.22.05",
        ];
        let mut memory = Value::Null;
        let (mut raised, mut out) = (0, 0);
        let mut first_raised: Vec<String> = Vec::new();
        let mut first_out: Vec<String> = Vec::new();
        for date in moments {
            let mut m = load(date);
            if !memory.is_null() {
                m.state.oblige.restore(&memory, m.now, false);
            }
            for k in 0..(5 * DAY / EVERY) {
                let at = m.now + k * EVERY;
                let start = m.now;
                m.now = at;
                m.run(0, EVERY);
                m.now = start;
                for alarm in std::mem::take(&mut m.state.gave_up) {
                    if alarm["code"] != json!("wake_player") {
                        continue;
                    }
                    raised += 1;
                    let key = text(&alarm["reason"]).to_string();
                    if !first_raised.contains(&key) {
                        first_raised.push(key.clone());
                    }
                    if m.state.oblige.admit_wake(&alarm).is_some() {
                        out += 1;
                        if !first_out.contains(&key) {
                            first_out.push(key);
                        }
                    }
                }
            }
            memory = m.state.oblige.memory(m.now + 5 * DAY);
        }
        eprintln!(
            "D4: {raised} wakes raised, {out} out; {} distinct first sightings, {} of them out",
            first_raised.len(),
            first_out.len()
        );
        assert!(raised > 0);
        assert_eq!(first_out, first_raised, "a first sighting was dropped");
        assert!(out < raised, "{out} of {raised}");
    }

    /// T20 (round 5, measures for more classes): every class of responders.json says how its
    /// effect is measured (the number, where it is read, which way is better) or that it cannot
    /// be measured and why; an obliged step on an army class reads the army back (1939.12.08.13:
    /// the front without divisions of Panzergruppe Ost, its division count), and an idle pool the
    /// idle capacity answered is measured from the monitor's own numbers (1940.03.07.12). Before
    /// round 5 only own soil, threatened states and the exchange had a number (failed first:
    /// the front's measure was 0 for an open issue, the idle answers had none).
    #[test]
    fn t20_more_classes_have_a_measured_effect() {
        let table = plan_oblige::responder_table(&json!({}));
        for row in list(&table, "classes") {
            let m = &row["measured"];
            assert!(
                (m["by"].is_string() && m["read"].is_string())
                    || (m["measured"] == json!("none") && m["why"].is_string()),
                "{row}"
            );
        }
        let gauged = |class: &str| {
            list(&table, "classes")
                .iter()
                .any(|r| r["class"] == json!(class) && r["measured"]["by"].is_string())
        };
        assert!(gauged("front_without_divisions") && !gauged("battle_being_lost"));
        // `whole`: through the whole tick; else the issue lanes' shortcut (`Moment::run`): over a
        // week of recorded reads that never change, every other lane finds the same work each
        // tick (a focus, a merge) and the idle answers' lane turn is never reached in the whole
        // tick, which says nothing about the measure
        let rows_of = |m: &mut Moment, days: GameHour, whole: bool| -> Vec<Value> {
            let dir =
                std::env::temp_dir().join(format!("hoi4-t20-{}-{}", std::process::id(), m.now));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::remove_file(dir.join("issue_outcomes.jsonl")).ok();
            m.state.issues.set_run_dir(&dir);
            if whole {
                m.ticks(days, EVERY);
            } else {
                m.run(days, EVERY);
            }
            let rows: Vec<Value> = std::fs::read_to_string(dir.join("issue_outcomes.jsonl"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .filter(|r: &Value| r["outcome"] == json!("measured"))
                .collect();
            std::fs::remove_dir_all(&dir).ok();
            rows
        };
        let mut m = load("1939.12.08.13");
        m.plan["obliged"]["choice_hours"] = json!(0);
        let rows = rows_of(&mut m, 3 * DAY, true);
        let front = rows
            .iter()
            .find(|r| r["class"] == json!("front_without_divisions"))
            .unwrap_or_else(|| panic!("no front measure: {rows:#?}"));
        assert!(front["before"].as_f64().is_some_and(|b| b > 0.0), "{front}");
        let mut m = load("1940.03.07.12");
        let period = plan_oblige::deadline(&m.plan, "medium").unwrap();
        let rows = rows_of(&mut m, period + 3 * DAY, false);
        let idle: Vec<&Value> = rows
            .iter()
            .filter(|r| text(&r["responder"]).starts_with("idle_capacity:"))
            .collect();
        assert!(
            !idle.is_empty(),
            "no idle measure: {rows:#?}\npending {:?}",
            m.state
                .oblige
                .pending
                .iter()
                .map(|(k, p)| format!("{k} {} {:?}", p.responder, p.due_at))
                .collect::<Vec<_>>()
        );
        assert!(
            idle.iter()
                .any(|r| r["before"].is_number() && r["after"].is_number()),
            "{idle:#?}"
        );
    }

    /// L0 (c9r-b0b, the first live bed): the own-soil duties through the LIVE route, the whole
    /// tick (`tick`: events, strategy, the war's turn, then the lanes), not the replay's shortcut
    /// that calls the issue lanes first. At war with an operation executing, the war's turn acts
    /// in every tick and returns; the lanes tick, where the obliged duties ran, never came: no
    /// duty was ever seen (plan_state.json oblige.seen {}), 17 held own states past deadline.
    #[test]
    fn l0_own_soil_duties_run_through_the_whole_tick() {
        // the whole tick reads what the shortcut never asked; a read the moment did not record
        // answers empty (an empty list is what a quiet game returns), found by running it
        let mut filled: Vec<String> = Vec::new();
        let (m, lines, errors) = loop {
            let mut m = load("live-c9r-b0b/1940.09.04.05");
            m.plan["obliged"]["choice_hours"] = json!(0);
            for t in &filled {
                m.tools.reads.push((t.clone(), json!({}), json!({})));
            }
            let (lines, errors) = m.ticks(DAY, EVERY);
            let missing = errors.iter().find_map(|e| {
                e.split("replay_unrecorded: ")
                    .nth(1)
                    .and_then(|r| r.split(':').next())
                    .map(str::to_string)
            });
            match missing {
                Some(t) if !filled.contains(&t) && filled.len() < 20 => filled.push(t),
                _ => break (m, lines, errors),
            }
        };
        let soil: Vec<&String> = lines.iter().filter(|l| l.contains("own soil")).collect();
        let held: Vec<String> = m
            .state
            .issues
            .open
            .iter()
            .filter(|i| text(&i["key"]).starts_with(plan_oblige::SOIL_CLASS))
            .map(|i| text(&i["id"]).to_string())
            .collect();
        assert!(held.len() >= 17, "{held:?}");
        let answered = held
            .iter()
            .filter(|id| m.state.oblige.steps_run(id) > 0)
            .count();
        assert!(
            answered > 0 && !soil.is_empty(),
            "{answered} of {} held own states answered in a day of whole ticks:\n{}\n{}",
            held.len(),
            lines
                .iter()
                .map(|l| l.chars().take(140).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n"),
            errors.join("\n")
        );
    }

    /// A live bed's moment through the whole tick (`tick`) over `hours`, one tick every `every`
    /// game hours; a read the moment did not record answers empty (found by running it).
    fn ticks_filled(
        date: &str,
        setup: &dyn Fn(&mut Moment),
        hours: GameHour,
        every: GameHour,
    ) -> (Moment, Vec<String>, Vec<String>) {
        let mut filled: Vec<String> = Vec::new();
        loop {
            let mut m = load(date);
            for t in &filled {
                m.tools.reads.push((t.clone(), json!({}), json!({})));
            }
            setup(&mut m);
            let (lines, errors) = m.ticks(hours, every);
            let missing = errors.iter().find_map(|e| {
                e.split("replay_unrecorded: ")
                    .nth(1)
                    .and_then(|r| r.split(':').next())
                    .map(str::to_string)
            });
            match missing {
                Some(t) if !filled.contains(&t) && filled.len() < 30 => filled.push(t),
                _ => return (m, lines, errors),
            }
        }
    }

    /// The live pace of bed L0 (c9r-l0b, 9 Dec 2026): 11 executor steps over 242 game hours
    /// (1940.09.01-09.11) in about 150 s of wall time, a step 5-31 s: about 16 game hours a
    /// tick, one input sequence each.
    const LIVE_L0_EVERY: GameHour = 16;

    /// A (c9r-l0b F5 rest, F9): every occupied or threatened own state gets a land order (or a
    /// logged reason why no army can reach it) inside the high deadline, at the live pace, with
    /// one input sequence a tick: 20 states at 1940.09.03.09 (19 held, one threatened) over
    /// seven regions. Live: 2 of 19 got an order in 10 game days and the other 17 only options
    /// on day 10.1, every option the same three armies at the same distance (F9). At the live
    /// pace one state a tick needs 20 x 16 = 320 game hours; the 48 hours of the deadline hold
    /// three ticks. Failed first: 18 of 20 without an order, Armee Pommern the default of 14.
    /// Redesign (coordinator 23:00): an enemy-held state counts as ordered when an attacking
    /// order went into its lost group; the own-soil orders of a tick are one input sequence.
    #[test]
    fn a_every_held_state_gets_an_order_inside_the_high_deadline_at_the_live_pace() {
        let deadline = plan_oblige::deadline(&json!({}), "high").unwrap();
        let (m, lines, errors) = ticks_filled(
            "live-c9r-l0b/1940.09.03.09",
            &l0d_setup,
            deadline - LIVE_L0_EVERY,
            LIVE_L0_EVERY,
        );
        let soil: Vec<(String, i64)> = m
            .state
            .issues
            .open
            .iter()
            .filter_map(|i| {
                let key = text(&i["key"]);
                plan_oblige::SOIL_CLASSES
                    .iter()
                    .any(|c| key.starts_with(c))
                    .then(|| {
                        (
                            text(&i["id"]).to_string(),
                            plan_oblige::subject_of(key).parse().ok(),
                        )
                    })
                    .and_then(|(id, s)| Some((id, s?)))
            })
            .collect();
        assert_eq!(soil.len(), 20, "{soil:?}");
        let acts = m.tools.acts.borrow();
        // an enemy-held state is ordered when an attacking order went into it or into its lost
        // group (one group, one arrow: redesign A)
        let mut ordered: HashSet<i64> = acts.iter().flat_map(|(n, a)| covered(n, a)).collect();
        for g in held_groups(&synthetic_graph(&m), &held_states(&m)) {
            if g.iter().any(|s| ordered.contains(s)) {
                ordered.extend(g);
            }
        }
        let reasons: Vec<String> = m
            .outcomes()
            .iter()
            .filter(|o| {
                let t = format!("{} {}", text(&o["outcome"]), text(&o["reason"]));
                t.contains("no army can reach") || t.contains("no army free to attack")
            })
            .map(|o| text(&o["id"]).to_string())
            .collect();
        let missed: Vec<&(String, i64)> = soil
            .iter()
            .filter(|(id, s)| !ordered.contains(s) && !reasons.contains(id))
            .collect();
        // C: no army is the default for every state
        let offers = &m.state.oblige.offered;
        let defaults: HashMap<String, usize> =
            offers.values().fold(HashMap::new(), |mut acc, (_, o)| {
                *acc.entry(text(&o["default"]).to_string()).or_default() += 1;
                acc
            });
        assert!(
            missed.is_empty() && defaults.values().all(|n| *n <= plan_oblige::GROUP_STATES),
            "{} of {} own states without an order or a reason in {deadline} game hours: {missed:?}\n\
             defaults {defaults:?}\n{}\n{}\n{}",
            missed.len(),
            soil.len(),
            lines
                .iter()
                .map(|l| l.chars().take(300).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n"),
            errors.join("\n"),
            m.acts_said()
        );
    }

    /// B (c9r-l0b F10, L2 again): an own-soil order the game refuses is followed at once, in
    /// the same tick and input sequence, by a different kind of order on the same state; when
    /// every kind is refused the step was attempted, not answered: its measured outcome says
    /// failed and the state stays due. Live: "No front line was placed" twice, then nothing on
    /// the state; the duty went to revise and the player as if answered.
    #[test]
    fn b_a_refused_own_soil_order_is_followed_by_another_kind_at_once() {
        let refused = || Error::new("input_readback_failed", "No front line was placed");
        let fail = |kinds: &'static [&'static str]| {
            move |m: &mut Moment| {
                // the ladder alone: no choice window before the first order
                m.plan["obliged"]["choice_hours"] = json!(0);
                // defended by a count (F26): the front comes first
                counted(m);
                for k in kinds {
                    m.tools
                        .refuse
                        .borrow_mut()
                        .insert(k.to_string(), (0..400).map(|_| refused()).collect());
                }
            }
        };
        // the front and the area defence refused: a move into the state in the same tick
        let (m, lines, _) = ticks_filled(
            "live-c9r-l0b/1940.09.03.09",
            &fail(&["hoi4_army_front", "hoi4_army_area_defense"]),
            0,
            LIVE_L0_EVERY,
        );
        let acts = m.tools.acts.borrow();
        let land: Vec<&(String, Value)> = acts
            .iter()
            .filter(|(n, a)| !covered(n, a).is_empty())
            .collect();
        let first = land.first().map(|(n, _)| n.clone());
        assert!(
            first.is_some()
                && land.iter().any(|(n, _)| n == "hoi4_army_move")
                && land.iter().any(|(n, _)| Some(n) != first.as_ref()),
            "one tick, first order refused, no other kind followed:\n{}\n{}",
            lines.join("\n"),
            m.acts_said()
        );
        drop(acts);
        // every kind refused: attempted, measured failed, still due at its step
        let (m, lines, _) = ticks_filled(
            "live-c9r-l0b/1940.09.03.09",
            &fail(&[
                "hoi4_army_front",
                "hoi4_army_area_defense",
                "hoi4_army_move",
            ]),
            0,
            LIVE_L0_EVERY,
        );
        let tried: Vec<String> = m
            .tools
            .acts
            .borrow()
            .iter()
            .filter(|(n, a)| !covered(n, a).is_empty())
            .map(|(_, a)| text(&a["army"]).to_string())
            .collect();
        let outcomes = m.outcomes();
        let failed: Vec<String> = outcomes
            .iter()
            .filter(|o| o["outcome"] == json!("measured") && o["closed"] == json!("failed"))
            .map(|o| text(&o["id"]).to_string())
            .collect();
        let answered: Vec<String> = failed
            .iter()
            .filter(|id| m.state.oblige.steps_run(id) > 0)
            .cloned()
            .collect();
        assert!(
            !tried.is_empty() && !failed.is_empty() && answered.is_empty(),
            "tried {tried:?}; measured failed {failed:?}; advanced anyway {answered:?}\n{}\n{}",
            lines.join("\n"),
            outcomes
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    /// Round 5 step 6 (choices), through the whole tick on the 1939.12.08.13 moment (one state an
    /// order, the choice window whole): a new offer wakes the player once (its own reason); a
    /// choice the order invariants refuse (an army the plan keeps in reserve) is no choice; an
    /// offer answered (a choice carried out, or the default at its hour) leaves the plan state,
    /// and the choice carried out is spent for that issue alone. Failed first: no wake aimed at
    /// an offer, and every answered offer stayed in `oblige.offered`.
    #[test]
    fn s6_choices_wake_are_checked_and_are_cleared_when_answered() {
        let setup = |m: &mut Moment| {
            m.plan["obliged"]["deadline_days"] = json!({"high": 400});
        };
        // D11: the defaults of the first tick, each with a wake of its own (what was done and
        // the alternatives); no offer waits
        let (m, _, _) = ticks_filled("1939.12.08.13", &setup, 0, EVERY);
        assert!(m.state.oblige.offered.is_empty(), "an offer waits");
        let wakes: Vec<&Value> = m
            .state
            .gave_up
            .iter()
            .filter(|a| text(&a["reason"]).starts_with("obliged:default:"))
            .collect();
        assert!(!wakes.is_empty());
        let mut reasons: Vec<&str> = wakes.iter().map(|w| text(&w["reason"])).collect();
        let n = reasons.len();
        reasons.sort_unstable();
        reasons.dedup();
        assert_eq!(reasons.len(), n, "a duty woke twice: {reasons:?}");
        let offer = wakes
            .iter()
            .find(|w| text(&w["message"]).contains("own soil 66"))
            .map(|w| json!({"armies": w["evidence"]["alternatives"]}))
            .expect("a default wake for 66");
        let first = text(&offer["armies"][0]["army"]).to_string();
        // a choice of an army the plan keeps in reserve: refused, the default at its hour
        let (m, _, _) = ticks_filled(
            "1939.12.08.13",
            &|m: &mut Moment| {
                setup(m);
                m.plan["war"]["reserve"] = json!([first]);
                m.plan["obliged"]["choices"] = json!({"own_state_enemy_held:66": first});
            },
            0,
            EVERY,
        );
        assert!(land_order_on(&m, 66)
            .iter()
            .all(|(_, a)| text(&a["army"]) != first));
        // a choice carried out: the offer is gone and the choice is spent for that issue
        let (m, _, _) = ticks_filled(
            "1939.12.08.13",
            &|m: &mut Moment| {
                setup(m);
                m.plan["obliged"]["choices"] = json!({"own_state_enemy_held:66": first});
            },
            EVERY,
            EVERY,
        );
        let id66 = m
            .state
            .issues
            .open
            .iter()
            .find(|i| i["key"] == json!("own_state_enemy_held:66"))
            .map(|i| text(&i["id"]).to_string())
            .unwrap();
        assert!(!land_order_on(&m, 66).is_empty(), "{}", m.acts_said());
        assert!(!m.state.oblige.offered.contains_key(&id66));
        assert_eq!(
            m.state
                .oblige
                .spent
                .get(&format!("own_state_enemy_held:66={first}")),
            Some(&id66)
        );
    }

    /// T13 (round 4): the war's idle rows in a war-first plan have an owner. live1206b filed
    /// `army_without_order:<army>`, `war_orders_silent` and `war_day_without_turn` under the lane
    /// `war`, which a war-first pass does not have; no lane answered them (Army 3 stood without
    /// an order 1939.11.30-1940.03.22). At every moment at war each such row finds a war-block
    /// step, and at 1939.12.08.13 the armies without an order are answered by that step with a
    /// standing order of their own within the window.
    #[test]
    fn t13_the_wars_idle_rows_in_a_war_first_plan_have_an_owner() {
        let mut checked = 0;
        for date in [
            "1939.09.09.14",
            "1939.10.09.10",
            "1939.11.30.10",
            "1939.12.08.13",
            "1940.03.14.21",
            "1940.03.22.05",
            "1940.10.08.24",
        ] {
            let m = load(date);
            assert!(
                m.state.war_active && m.plan["war"]["first"].is_null(),
                "{date}"
            );
            let owners = issue_owners(&m.plan, true);
            for i in m.state.issues.open.iter().filter(|i| {
                plan_oblige::is_idle(i, true)
                    && plan_issues::executor_lane(text(&i["lane"])) == "war"
            }) {
                checked += 1;
                assert!(
                    idle_lane(i, &m.state.issues.open, &owners).is_some(),
                    "{date}: {} has no lane",
                    i["key"]
                );
            }
        }
        assert!(checked >= 10, "{checked}");
        let mut m = load("1939.12.08.13");
        // (the live grouping: group_states as the plan says, 8 by default; GATES AUDIT 10 Dec)
        let rows: Vec<(String, String)> = m
            .state
            .issues
            .open
            .iter()
            .filter(|i| text(&i["key"]).starts_with("army_without_order:"))
            .map(|i| {
                (
                    text(&i["id"]).to_string(),
                    text(&i["key"])
                        .rsplit(':')
                        .next()
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect();
        assert!(rows.len() >= 2, "{rows:?}");
        let (lines, errors) = m.run(WINDOW, EVERY);
        let outcomes = m.outcomes();
        // an army the own-soil duties already sent (a detachment's move, redesign A) has its
        // order: the idle row is answered by it
        let by_duty: HashSet<String> = m
            .tools
            .acts
            .borrow()
            .iter()
            .filter(|(n, a)| !covered(n, a).is_empty())
            .map(|(_, a)| text(&a["army"]).to_string())
            .collect();
        let answered: Vec<&(String, String)> = rows
            .iter()
            .filter(|(id, army)| {
                by_duty.contains(army)
                    || outcomes.iter().any(|o| {
                        o["id"] == json!(id) && o["outcome"] == json!("idle_capacity:idle_armies")
                    })
            })
            .collect();
        assert!(
            !answered.is_empty(),
            "no army without an order answered by idle_armies: {:?}\n{}\n{}",
            outcomes
                .iter()
                .filter(|o| rows.iter().any(|(id, _)| o["id"] == json!(id)))
                .collect::<Vec<_>>(),
            lines.join("\n"),
            errors.join("\n")
        );
        assert!(outcomes
            .iter()
            .all(|o| !(rows.iter().any(|(id, _)| o["id"] == json!(id))
                && o["outcome"] == json!("idle_capacity:no_lane"))));
        let ordered: Vec<String> = m
            .tools
            .acts
            .borrow()
            .iter()
            .filter(|(n, _)| {
                n == "hoi4_army_area_defense" || n == "hoi4_army_front" || n == "hoi4_army_move"
            })
            .map(|(_, a)| text(&a["army"]).to_string())
            .filter(|a| rows.iter().any(|(_, army)| army == a))
            .collect();
        assert!(
            !ordered.is_empty(),
            "no standing order to {rows:?}:\n{}",
            m.acts_said()
        );
    }

    /// The monitor lane of a table row not open in the run's issues (the unit test's column).
    fn table_lane(key: &str) -> &'static str {
        if key.contains("air_wings") {
            "air"
        } else {
            "politics"
        }
    }

    /// T10: news.234 (one option, news.234.c) was refused twice by its read-back in the run
    /// (I0466, input_readback_failed) and sent unchanged five times (I0475). GATE names
    /// 1940.03.14.21, where the event is not yet open in any recorded read; the nearest moment
    /// with it open is 1940.03.22.05. With the run's two refusals replayed, the answer is a valid
    /// option, never sent twice in one game hour, and once it takes it is not sent again. With the
    /// host's later `event_options` {"news.234": 2} (an index the event does not have) the answer
    /// is still a valid option.
    #[test]
    fn t10_a_one_option_news_event_is_answered_once_with_a_valid_option() {
        for planned in [None, Some(2_u64)] {
            let mut m = load("1940.03.22.05");
            let options = m
                .tools
                .call("hoi4_events", &json!({}))
                .ok()
                .and_then(|e| {
                    list(&e, "events")
                        .iter()
                        .find(|x| x["event"] == json!("news.234"))
                        .map(|x| list(x, "options").len())
                })
                .expect("news.234 open at 1940.03.22.05");
            if let Some(i) = planned {
                m.plan["event_options"]["news.234"] = json!(i);
            }
            let refusal = || {
                Error::new(
                    "input_readback_failed",
                    "event answered: expected game change not observed",
                )
            };
            m.tools
                .refuse
                .borrow_mut()
                .insert("hoi4_event_choose".into(), vec![refusal(), refusal()]);
            let (lines, errors) = m.ticks(WINDOW, 2);
            let sent: Vec<Value> = m
                .tools
                .sent("hoi4_event_choose")
                .into_iter()
                .filter(|a| a["event"] == json!("news.234"))
                .collect();
            assert!(
                !sent.is_empty(),
                "{planned:?}: news.234 never answered:\n{}\n{}",
                lines.join("\n"),
                errors.join("\n")
            );
            for a in &sent {
                let ok = a["option"].as_u64().is_some_and(|i| (i as usize) < options)
                    || a["option"] == json!("news.234.c");
                assert!(ok, "{planned:?}: invalid option {a} of {options}");
            }
            // two refusals and the answer that took: three sends at most, never after it took
            assert!(
                sent.len() <= 3,
                "{planned:?}: sent {} times: {sent:?}",
                sent.len()
            );
            assert!(m.tools.refuse.borrow()["hoi4_event_choose"].is_empty() || sent.len() < 3);
        }
    }

    /// C7 ON THE RESPONSIVE GAME (coordinator 9, 10 Dec: a class-A gate for idle capacity). The
    /// invented bed with the game's research: three empty slots, nine technologies open, each
    /// taking four game days. Over twelve game days every slot runs: no slot stands empty more
    /// than a quarter of the time in the game, and every start the executor sent the game took.
    #[test]
    fn c7_research_slots_stand_idle_at_most_a_quarter_of_the_time() {
        let techs = [
            "construction1",
            "basic_machine_tools",
            "electronic_mechanical_engineering",
            "radio",
            "infantry_weapons1",
            "support_weapons",
            "tech_engineers",
            "tech_recon",
            "fuel_silos",
        ];
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                m.plan["research_priority"] = json!(techs);
                m.game_on();
                m.game().research = Some(super::super::plan_replay_game::Research {
                    slots: vec![None, None, None],
                    researched: Vec::new(),
                    available: techs.iter().map(|t| t.to_string()).collect(),
                    hours: 4 * DAY,
                    idle: vec![0, 0, 0],
                });
            },
            0,
            LIVE_L0D_EVERY,
        );
        let start = m.now;
        for _ in 0..12 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
        }
        let span = m.now - start;
        let g = m.game();
        let r = g.research.as_ref().expect("research");
        let idle = r.idle.clone();
        let refused = m.tools.contract.borrow().len();
        let sent = m.tools.sent("hoi4_research_start").len();
        assert!(
            idle.iter().all(|h| *h * 4 <= span) && sent > 0,
            "idle hours per slot {idle:?} of {span}; researched {:?}; starts sent {sent} \
             (contract refusals {refused})\n{}",
            r.researched,
            m.acts_said()
        );
    }

    /// C8 ON THE RESPONSIVE GAME (coordinator 9, 10 Dec: a class-A gate for production). The
    /// invented bed with the game's production: the divisions lack 30 artillery that no line
    /// makes (the game's missing_equipment_production alert is lit), ten military factories,
    /// once with two of them idle and once all on the rifle line. Within three game days the
    /// game has exactly one artillery line, its alert is out, and no line was emptied.
    #[test]
    fn c8_an_equipment_the_divisions_lack_gets_one_line_in_the_game() {
        for rifles in [8_i64, 10] {
            let (mut m, _, _) = ticks_filled(
                INVENTED,
                &|m| {
                    m.game_on();
                    m.game().production = Some(super::super::plan_replay_game::Production {
                        military: 10,
                        lines: vec![("infantry_equipment_1".into(), rifles)],
                        short: vec![("artillery_equipment".into(), 30.0)],
                    });
                },
                0,
                LIVE_L0D_EVERY,
            );
            for _ in 0..3 {
                m.now += DAY;
                m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            }
            let g = m.game();
            let p = g.production.as_ref().expect("production");
            let artillery = p
                .lines
                .iter()
                .filter(|(e, f)| e.starts_with("artillery_equipment") && *f > 0)
                .count();
            let emptied = p.lines.iter().any(|(_, f)| *f <= 0);
            assert!(
                artillery == 1 && p.unmade().is_empty() && !emptied,
                "{rifles} on rifles: lines {:?}; unmade {:?}; notes {:?}\n{}",
                p.lines,
                p.unmade(),
                [
                    "missing_equipment_production",
                    "production_balance",
                    "alerts",
                    "equipment_fill",
                    "stockpile"
                ]
                .iter()
                .map(|k| format!("{k}: {:?}", super::super::plan_manage::note_of(&m.state, k)))
                .collect::<Vec<_>>(),
                m.acts_said()
            );
        }
    }

    /// C12 ON THE RESPONSIVE GAME (coordinator 9, 10 Dec: a class-A gate for affairs orders the
    /// game did not apply). The invented bed with the game's political power (30, +2 a day) and
    /// a decision the plan's rule takes, costing 50, its cost not shown on the panel: a take
    /// before the power is there does nothing in the game (read back unchanged). Over twenty
    /// game days the game takes the decision exactly once, no take is sent after it was taken,
    /// and the takes it did not apply are few (the executor rests them).
    #[test]
    fn c12_a_decision_the_game_did_not_apply_is_taken_once_when_it_can_be() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                m.plan["decision_rules"] = json!([{"id": "d1", "decision": "dec_a", "max": 1}]);
                m.game_on();
                m.game().affairs = Some(super::super::plan_replay_game::Affairs {
                    power: 30.0,
                    per_day: 2.0,
                    offered: vec![("dec_a".into(), 50.0, false)],
                    taken: Vec::new(),
                });
            },
            0,
            LIVE_L0D_EVERY,
        );
        for _ in 0..20 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
        }
        let taken = m
            .game()
            .affairs
            .as_ref()
            .map(|f| f.taken.clone())
            .unwrap_or_default();
        let sent = m.tools.sent("hoi4_decision_take").len();
        assert!(
            taken.len() == 1 && sent <= 6,
            "taken in the game {taken:?}; takes sent {sent}\n{}",
            m.acts_said()
        );
    }

    /// F77 (R-zr4; live zre3: army_move Armee Pommern -> 62 NotApplied 16 times, zre1 3 times;
    /// zra: hoi4_army_offensive army_has_no_front 18 times) ONE REFUSAL LEDGER: on the as-live
    /// L3 bed with the responsive game, every move the game does not apply (action_not_applied,
    /// as in zre3) for five game days: no order goes out identically more than twice.
    #[test]
    fn f77_no_refused_order_goes_identically_more_than_twice() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w23l3_bed(m);
                m.game_on();
                m.tools.refuse.borrow_mut().insert(
                    "hoi4_army_move".into(),
                    (0..400)
                        .map(|_| {
                            Error::new(
                                "action_not_applied",
                                "The action did not reach its target (NotApplied)",
                            )
                        })
                        .collect(),
                );
            },
            0,
            LIVE_L0D_EVERY,
        );
        for _ in 0..5 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
        }
        let mut by: HashMap<String, usize> = HashMap::new();
        for (t, a) in m.tools.acts.borrow().iter() {
            if t == "hoi4_army_move" {
                let mut a = a.clone();
                if let Some(o) = a.as_object_mut() {
                    o.remove("request_id");
                    o.remove("lease_token");
                }
                *by.entry(a.to_string()).or_default() += 1;
            }
        }
        let over: Vec<(String, usize)> = by
            .into_iter()
            .filter(|(_, n)| *n > 2)
            .map(|(a, n)| (a.chars().take(160).collect(), n))
            .collect();
        assert!(
            over.is_empty(),
            "sent identically more than twice: {over:?}"
        );
    }

    /// C11 ON THE RESPONSIVE GAME (coordinator 9, 10 Dec: a class-A gate; the audit's D19: in
    /// t10 the fake closed the event itself). At 1940.03.22.05 news.234 (one option) is open in
    /// the game; its first two answers are refused by the read-back (as in the run). The game
    /// closes the event only when it takes a valid option. For the default and for a planned
    /// index the event does not have: the game took exactly one answer, a valid one, news.234 is
    /// no longer open in the game, and no answer went after it closed.
    #[test]
    fn c11_an_event_is_closed_by_the_game_only_after_a_valid_answer() {
        for planned in [None, Some(2_u64)] {
            let mut m = load("1940.03.22.05");
            m.game_on();
            if let Some(i) = planned {
                m.plan["event_options"]["news.234"] = json!(i);
            }
            let refusal = || {
                Error::new(
                    "input_readback_failed",
                    "event answered: expected game change not observed",
                )
            };
            m.tools
                .refuse
                .borrow_mut()
                .insert("hoi4_event_choose".into(), vec![refusal(), refusal()]);
            m.ticks(WINDOW, 2);
            let sent = m
                .tools
                .sent("hoi4_event_choose")
                .into_iter()
                .filter(|a| a["event"] == json!("news.234"))
                .count();
            let g = m.game();
            let took: Vec<&(String, Value)> =
                g.answered.iter().filter(|(e, _)| e == "news.234").collect();
            let open = list(&g.events, "events")
                .iter()
                .any(|e| e["event"] == json!("news.234"));
            assert!(
                took.len() == 1 && !open && sent == 3,
                "{planned:?}: the game took {took:?}; still open {open}; answers sent {sent} \
                 (two refused, one taken)\n{}",
                m.acts_said()
            );
        }
    }

    /// T11: a front without divisions at war is a real problem the obliged chain answers, not
    /// idling. GATE names 1939.09.09.14, where no front_without_divisions issue is open in the
    /// run's issues (none between 1939.07.08 and 1939.11.05); the moment used is 1940.03.07.12,
    /// at war, with I0452 (Army 2) and I0128 (Panzergruppe Nord) open, classed idling by the
    /// monitor.
    #[test]
    fn t11_a_front_without_divisions_at_war_is_obliged() {
        let mut m = load("1940.03.07.12");
        let ids: Vec<String> = m
            .state
            .issues
            .open
            .iter()
            .filter(|i| text(&i["key"]).starts_with("front_without_divisions"))
            .map(|i| text(&i["id"]).to_string())
            .collect();
        assert!(ids.len() >= 2, "{ids:?}");
        let (lines, errors) = m.run(WINDOW, EVERY);
        let outcomes = m.outcomes();
        for id in &ids {
            let rows: Vec<&Value> = outcomes.iter().filter(|o| o["id"] == json!(id)).collect();
            assert!(
                rows.iter()
                    .any(|o| text(&o["outcome"]).starts_with("obliged:")),
                "{id} not obliged: {rows:?}\n{}\n{}",
                lines.join("\n"),
                errors.join("\n")
            );
            assert!(
                !rows
                    .iter()
                    .any(|o| text(&o["outcome"]).starts_with("idle_capacity")),
                "{id} answered as idle capacity: {rows:?}"
            );
        }
    }

    /// T12, 1940.08.02.05: op_eastprussia, op_france and op_lowlands are no longer in the plan
    /// (the host removed them), yet the run's plan_state.json still carried their steps, so the
    /// snapshot's executor.operations listed op_eastprussia as executing. After a tick the
    /// executor's memory names no operation the plan does not hold, and no removed operation
    /// counts as executing or preparing.
    #[test]
    fn t12_an_operation_absent_from_the_plan_leaves_no_executor_state() {
        let mut m = load("1940.08.02.05");
        let ids: Vec<String> = list(&m.plan, "operations")
            .iter()
            .filter_map(|o| o["id"].as_str().map(String::from))
            .collect();
        let absent: Vec<String> = m.snap["executor"]["operations"]
            .as_object()
            .map(|o| o.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter(|k| k.starts_with("op_") && !ids.contains(k))
            .collect();
        assert!(absent.contains(&"op_eastprussia".to_string()), "{absent:?}");
        // the run's steps of the removed operations, as its plan_state.json held them (memory.json)
        assert!(m.state.done.contains_key("op:op_eastprussia:exec"));
        m.run(EVERY, EVERY);
        let memory = m.state.memory(m.now + EVERY);
        let left: Vec<&String> = memory["done"]
            .as_object()
            .map(|d| d.keys().collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter(|k| {
                k.split(':')
                    .nth(1)
                    .is_some_and(|id| absent.iter().any(|a| a == id))
                    && k.split(':').count() >= 3
            })
            .collect();
        assert!(
            left.is_empty(),
            "executor state of removed operations: {left:?}"
        );
        assert!(!plan_operation::executing_any(&m.state));
        assert!(!plan_operation::preparing(&m.state));
    }

    /// Bed L0D (c9r-l0d, 9 Dec 2026, binary -v, backend auto): 18 executor ticks over 240 game
    /// hours (1940.09.01.01-09.11.08), about 13 game hours a tick.
    const LIVE_L0D_EVERY: GameHour = 13;

    /// A province graph shaped as `hoi4_province_graph` answers it (`provinces` rows with
    /// `province`, `state_id`, `borders[].province`), synthesized from the fixture's state
    /// positions: one province per state (id state*10+1), bordering the provinces of the states
    /// nearer than 1.5 median nearest-neighbour spacings. The live beds recorded no graph read.
    fn synthetic_graph(m: &Moment) -> Value {
        graph_of(&m.tools.states)
    }

    /// The enemy-held own states of the moment's hoi4_wars read.
    fn held_states(m: &Moment) -> Vec<i64> {
        m.tools
            .reads
            .iter()
            .find(|(t, _, _)| t == "hoi4_wars")
            .map(|(_, _, b)| {
                list(b, "occupied_own_states")
                    .iter()
                    .filter_map(|r| r["state_id"].as_i64())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The groups of adjacent states among `held` in a graph read (connected parts).
    fn held_groups(graph: &Value, held: &[i64]) -> Vec<Vec<i64>> {
        let adj = plan_oblige::state_adjacency(graph);
        plan_oblige::lost_groups(held, &adj)
    }

    /// C (c9 coordinator 23:00, l0d F21): every group of enemy-held own states gets its first
    /// ATTACKING order (a move into one of its states, or an offensive whose target is one of
    /// them) inside two game days at the bed's live pace, entering through the whole tick on the
    /// l0d fixture. Live: offers for 18 of 19 at day 8.5, one order at day 10. The check the
    /// coordinator asked for is printed: how many of the 19 states get an attacking order (their
    /// own, or their group's offensive) inside two game days.
    #[test]
    fn c_every_lost_group_gets_an_attacking_order_inside_two_game_days_at_the_l0d_pace() {
        let two_days = 2 * DAY;
        let (m, lines, errors) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &|m: &mut Moment| {
                l0d_setup(m);
                monitor_cut(m);
            },
            two_days,
            LIVE_L0D_EVERY,
        );
        let held = held_states(&m);
        assert_eq!(held.len(), 19, "{held:?}");
        let groups = held_groups(&synthetic_graph(&m), &held);
        let acts = m.tools.acts.borrow();
        let mut attacked: HashMap<i64, GameHour> = HashMap::new();
        for &(at, from, to) in &m.marks {
            for (n, a) in &acts[from..to] {
                let Some(s) = a["state_id"].as_i64().filter(|s| held.contains(s)) else {
                    continue;
                };
                if n == "hoi4_army_move" || n == "hoi4_army_offensive" {
                    attacked.entry(s).or_insert(at);
                }
            }
        }
        let start = m.marks.first().map_or(m.now, |x| x.0);
        // B: a group no free force can attack is held and put to the player as a decision (which
        // front to strip), with the numbers: decided, not forgotten
        let decided: HashSet<i64> = m
            .state
            .gave_up
            .iter()
            .filter_map(|a| text(&a["reason"]).strip_prefix("obliged:force:"))
            .filter_map(|s| s.split(':').next()?.parse().ok())
            .collect();
        let in_time = |s: &i64| attacked.get(s).is_some_and(|at| *at <= start + two_days);
        let missed: Vec<&Vec<i64>> = groups
            .iter()
            .filter(|g| !g.iter().any(in_time) && !g.iter().any(|s| decided.contains(s)))
            .collect();
        let held_for_force: Vec<&Vec<i64>> = groups
            .iter()
            .filter(|g| !g.iter().any(in_time) && g.iter().any(|s| decided.contains(s)))
            .collect();
        let states_in_time = groups
            .iter()
            .filter(|g| g.iter().any(in_time))
            .map(|g| g.len())
            .sum::<usize>();
        // never an area defence over an enemy-held state (F20)
        let area_on_held: Vec<&Value> = acts
            .iter()
            .filter(|(n, a)| {
                n == "hoi4_army_area_defense" && ints(&a["states"]).iter().any(|s| held.contains(s))
            })
            .map(|(_, a)| a)
            .collect();
        eprintln!(
            "l0d check: {states_in_time} of {} enemy-held states get an attacking order (their own \
             or their group's) inside two game days; held for want of force and put to the \
             player: {held_for_force:?}; groups {groups:?}; first attack hours {attacked:?}",
            held.len()
        );
        assert!(
            missed.is_empty() && area_on_held.is_empty(),
            "groups with no attacking order inside two game days: {missed:?}; area defences on \
             enemy-held states: {area_on_held:?}\n{}\n{}\n{}\n{}",
            m.outcomes()
                .iter()
                .map(|o| format!(
                    "{} {} {}",
                    o["hour"],
                    text(&o["id"]),
                    o["reason"]
                        .as_str()
                        .or(o["effect"].as_str())
                        .unwrap_or_default()
                        .chars()
                        .take(160)
                        .collect::<String>()
                ))
                .collect::<Vec<_>>()
                .join("\n"),
            lines
                .iter()
                .map(|l| l.chars().take(300).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n"),
            errors.join("\n"),
            m.acts_said()
        );
    }

    /// The l0d moment's synthetic read: the province graph (`synthetic_graph`); the division
    /// list is the moment's own (`load`).
    fn l0d_setup(m: &mut Moment) {
        let g = synthetic_graph(m);
        m.tools
            .reads
            .push(("hoi4_province_graph".into(), json!({}), g));
    }

    /// ITEM 4 A LOST POSITION (coordinator 9, 07:47 and 08:24; w24c on the 1940 save: ten days
    /// gave 0 retaken and 0 lost; 19 own states held, 505 player rows, detachments of two to
    /// five divisions sent again and again onto 5, 188 and 763): when the enemy counted on all
    /// lost groups needs more than every army can give past what its front keeps, or a whole
    /// attack window retook no state, the executor says so ONCE: one finding and wake
    /// (own_soil_position) with the numbers (states lost then and now, groups, enemy counted,
    /// needed, can give, kept by the holding rule) and which groups the force goes to (the
    /// capital's first); the groups beyond it get no order after it over the next game days,
    /// and the finding is not said again while the numbers stand. Here nothing is retaken (the
    /// replay's ground stands) over six game days.
    #[test]
    fn item4_a_position_beyond_restoring_is_one_finding_and_no_small_attempts() {
        let (mut m, _, _) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &|m: &mut Moment| {
                l0d_setup(m);
                counted(m);
                monitor_cut(m);
                m.tools.as_live.set(true);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let mut said_at = None;
        for _ in 0..6 {
            m.now += DAY;
            let n = m.tools.acts.borrow().len();
            m.ticks(0, LIVE_L0D_EVERY);
            if said_at.is_none()
                && m.state
                    .gave_up
                    .iter()
                    .any(|w| w["rule"] == json!("own_soil_position"))
            {
                said_at = Some(m.tools.acts.borrow().len().max(n));
            }
        }
        let wakes: Vec<&Value> = m
            .state
            .gave_up
            .iter()
            .filter(|w| w["rule"] == json!("own_soil_position"))
            .collect();
        let held_groups: Vec<i64> = wakes
            .first()
            .map(|w| {
                w["evidence"]["held"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(ints)
                    .collect()
            })
            .unwrap_or_default();
        let ordered_beyond: Vec<Value> = m.tools.acts.borrow()[said_at.unwrap_or(0)..]
            .iter()
            .filter(|(t, a)| {
                ["hoi4_army_move", "hoi4_army_front", "hoi4_army_offensive"].contains(&t.as_str())
                    && a["state_id"]
                        .as_i64()
                        .is_some_and(|s| held_groups.contains(&s))
            })
            .map(|(_, a)| a.clone())
            .collect();
        let msg = wakes
            .first()
            .map(|w| text(&w["message"]).to_string())
            .unwrap_or_default();
        assert!(
            wakes.len() == 1
                && !held_groups.is_empty()
                && ordered_beyond.is_empty()
                && msg.contains("need")
                && msg.contains("can give")
                && msg.contains("keep"),
            "{} wakes; held {held_groups:?}; ordered beyond {ordered_beyond:?}\n{msg}",
            wakes.len()
        );
    }

    /// F26: the wars reads as the bridge's `enemy_divisions` will give them: each enemy-held own
    /// state's row carries a count (here the border spread, rounded), so the group is defended
    /// by a count, not an estimate.
    fn counted(m: &mut Moment) {
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t != "hoi4_wars" {
                continue;
            }
            let est: Vec<(i64, f64)> = list(body, "occupied_own_states")
                .iter()
                .filter_map(|r| r["state_id"].as_i64())
                .map(|s| (s, plan_oblige::enemy_in_state(body, s).round()))
                .collect();
            if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                for r in rows.iter_mut() {
                    if let Some((_, n)) =
                        est.iter().find(|(s, _)| r["state_id"].as_i64() == Some(*s))
                    {
                        r["enemy_divisions"] = json!(n);
                    }
                }
            }
        }
    }

    /// The monitor's own cut of issues_open.json (hoi4_live/observe/issues.py `flush`: the
    /// open issues sorted overdue first, then by severity and first sight, the first 60 only),
    /// applied to the moment's file as the run's executor read it after its first tick.
    fn monitor_cut(m: &mut Moment) {
        let path = m.run_dir.join("issues_open.json");
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        // the rows the run's monitor marked overdue the hour after the moment
        let later = std::fs::read_to_string(m.run_dir.join("overdue_next_hour.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .unwrap_or_else(|| {
                read_json(&fixture(
                    "live-c9r-l0d/1940.09.01.01",
                    "overdue_next_hour.json",
                ))
            });
        let overdue: Vec<String> = strings(&later, "ids");
        if let Some(rows) = v["issues"].as_array_mut() {
            for r in rows.iter_mut() {
                if overdue.iter().any(|i| i == text(&r["id"])) {
                    r["overdue"] = json!(true);
                }
            }
        }
        let sev = |i: &Value| match text(&i["severity"]) {
            "high" => 0,
            "medium" => 1,
            "low" => 2,
            _ => 3,
        };
        if let Some(rows) = v["issues"].as_array_mut() {
            rows.sort_by_key(|i| {
                (
                    i["overdue"] != json!(true),
                    sev(i),
                    text(&i["first_seen"]).to_string(),
                )
            });
            rows.truncate(60);
        }
        std::fs::write(&path, v.to_string()).unwrap();
        m.state.issues.open = v["issues"].as_array().cloned().unwrap_or_default();
    }

    /// The orders a run sent, with the hour of the tick that sent each.
    fn acts_at(m: &Moment) -> Vec<(GameHour, String, Value)> {
        let acts = m.tools.acts.borrow();
        let mut out = Vec::new();
        for &(at, from, to) in &m.marks {
            for (n, a) in &acts[from..to] {
                out.push((at, n.clone(), a.clone()));
            }
        }
        out
    }

    /// REDESIGN A(i) (probe A1): a lost group where our country sees no enemy division (l0d:
    /// East Prussia's 5, 188, 763, held by ENG and FRA with no division on any border row) gets
    /// a detachment of at most two divisions moved into a province of each of its states, in
    /// one tick; never a front, an area defence or an execute on it.
    #[test]
    fn a_a_lost_group_without_enemy_units_gets_detachments_moved_into_its_provinces() {
        let (m, lines, errors) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &l0d_setup,
            2 * DAY,
            LIVE_L0D_EVERY,
        );
        let held = held_states(&m);
        let graph = synthetic_graph(&m);
        let wars = m
            .tools
            .reads
            .iter()
            .find(|(t, _, _)| t == "hoi4_wars")
            .map(|r| r.2.clone())
            .unwrap();
        let quiet: Vec<Vec<i64>> = held_groups(&graph, &held)
            .into_iter()
            .filter(|g| {
                g.iter()
                    .all(|s| plan_oblige::enemy_in_state(&wars, *s) <= 0.0)
            })
            .collect();
        assert!(!quiet.is_empty(), "no quiet group in the fixture");
        let acts = acts_at(&m);
        for g in &quiet {
            // (the first sending of each: F33 (b) sends a move again once when its effect is
            // absent)
            let moves: Vec<&(GameHour, String, Value)> = acts
                .iter()
                .enumerate()
                .filter(|(i, (_, n, a))| {
                    n == "hoi4_army_move"
                        && a["state_id"].as_i64().is_some_and(|s| g.contains(&s))
                        && !acts[..*i].iter().any(|(_, m, b)| m == n && b == a)
                })
                .map(|(_, x)| x)
                .collect();
            let other: Vec<&(GameHour, String, Value)> = acts
                .iter()
                .filter(|(_, n, a)| {
                    n != "hoi4_army_move"
                        && (a["state_id"].as_i64().is_some_and(|s| g.contains(&s))
                            || ints(&a["states"]).iter().any(|s| g.contains(s)))
                })
                .collect();
            let into: HashSet<i64> = moves
                .iter()
                .filter_map(|x| x.2["state_id"].as_i64())
                .collect();
            let ticks: HashSet<GameHour> = moves.iter().map(|x| x.0).collect();
            assert!(
                g.iter().all(|s| into.contains(s))
                    && ticks.len() == 1
                    && moves.iter().all(|(_, _, a)| {
                        let n = a["divisions"].as_array().map_or(0, Vec::len);
                        (1..=2).contains(&n)
                            && a["province_id"].as_i64()
                                == a["state_id"].as_i64().map(|s| s * 10 + 1)
                    })
                    && other.is_empty(),
                "group {g:?}: moves {moves:?}, other orders {other:?}\n{}\n{}\n{}",
                lines.join("\n"),
                errors.join("\n"),
                m.acts_said()
            );
        }
    }

    /// REDESIGN A(ii) (probes A3, B; F22): a lost group where enemy divisions are seen gets, from
    /// every army committed to it, a front on the contact, ONE offensive whose target is the
    /// group's deepest state (all armies the same target) and then the execute; an execute
    /// never follows a front without an offensive.
    #[test]
    fn a_a_defended_lost_group_gets_fronts_one_offensive_into_its_deepest_state_and_execute() {
        let (m, lines, errors) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &|m: &mut Moment| {
                l0d_setup(m);
                counted(m);
            },
            2 * DAY,
            LIVE_L0D_EVERY,
        );
        let held = held_states(&m);
        let graph = synthetic_graph(&m);
        let adj = plan_oblige::state_adjacency(&graph);
        let acts = acts_at(&m);
        let offensives: Vec<&(GameHour, String, Value)> = acts
            .iter()
            .filter(|(_, n, _)| n == "hoi4_army_offensive")
            .collect();
        assert!(
            !offensives.is_empty(),
            "no offensive:\n{}\n{}",
            lines.join("\n"),
            m.acts_said()
        );
        for (_, _, o) in &offensives {
            let s = o["state_id"].as_i64().unwrap();
            let g = held_groups(&graph, &held)
                .into_iter()
                .find(|g| g.contains(&s))
                .expect("an offensive into a lost group");
            let own: HashSet<i64> = list(&m.tools.states, "states")
                .iter()
                .filter(|r| text(&r["controller"]) == "GER")
                .filter_map(|r| r["state_id"].as_i64())
                .collect();
            let contact = plan_oblige::contact_states(&g, &adj, &own);
            assert_eq!(
                Some(s),
                plan_oblige::deepest_state(&g, &adj, &contact),
                "offensive {o} not into the deepest state of {g:?}"
            );
        }
        // per army: front, offensive, execute in that order; no execute without an offensive
        let armies: HashSet<String> = offensives
            .iter()
            .map(|x| text(&x.2["army"]).to_string())
            .collect();
        for a in &armies {
            let seq: Vec<&str> = acts
                .iter()
                .filter(|(_, n, x)| text(&x["army"]) == a && n.starts_with("hoi4_army_"))
                .map(|(_, n, x)| match n.as_str() {
                    "hoi4_army_plan" if x["execute"] == json!(true) => "execute",
                    n => n.trim_start_matches("hoi4_army_"),
                })
                .collect();
            let f = seq.iter().position(|n| *n == "front");
            let o = seq.iter().position(|n| *n == "offensive");
            let x = seq.iter().position(|n| *n == "execute");
            assert!(
                matches!((f, o, x), (Some(f), Some(o), Some(x)) if f < o && o < x),
                "{a}: {seq:?}\n{}\n{}",
                errors.join("\n"),
                m.acts_said()
            );
        }
        // an army given a front on a lost state and an execute had an offensive first
        for (_, _, f) in acts.iter().filter(|(_, n, a)| {
            n == "hoi4_army_front" && a["state_id"].as_i64().is_some_and(|s| held.contains(&s))
        }) {
            let a = text(&f["army"]);
            let executed = acts.iter().any(|(_, n, x)| {
                n == "hoi4_army_plan" && x["execute"] == json!(true) && text(&x["army"]) == a
            });
            assert!(
                !executed || armies.contains(a),
                "{a}: front and execute without an offensive (F22)\n{}",
                m.acts_said()
            );
        }
    }

    /// The quiet lost group of the l0d moment (no enemy division seen in any of its states).
    fn quiet_group(m: &Moment) -> Vec<i64> {
        let wars = m
            .tools
            .reads
            .iter()
            .find(|(t, _, _)| t == "hoi4_wars")
            .map(|r| r.2.clone())
            .unwrap();
        held_groups(&synthetic_graph(m), &held_states(m))
            .into_iter()
            .find(|g| {
                g.iter()
                    .all(|s| plan_oblige::enemy_in_state(&wars, *s) <= 0.0)
            })
            .expect("a quiet group")
    }

    /// REDESIGN B, F26: an attack that takes no ground in its window is measured `failed` and is
    /// not repeated unchanged (the recorded game never changes: nothing is retaken): the quiet
    /// group (no count of enemy divisions) gets larger detachments in the reserve order, each a
    /// move of named divisions (never a whole army), or the player is woken (item 4: or the
    /// position finding holds it). Too little force
    /// anywhere for a counted defence (a ratio no army list meets): the contact is held by a
    /// front without an offensive and the player is woken with the numbers.
    #[test]
    fn b_an_attack_without_ground_escalates_and_too_little_force_holds_and_wakes() {
        let window = DAY;
        let (m, lines, errors) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &|m: &mut Moment| {
                l0d_setup(m);
                m.plan["obliged"]["attack_window_days"] = json!(1);
            },
            3 * window,
            LIVE_L0D_EVERY,
        );
        let quiet = quiet_group(&m);
        let acts = acts_at(&m);
        let on_quiet = |a: &Value| a["state_id"].as_i64().is_some_and(|s| quiet.contains(&s));
        let first = acts
            .iter()
            .find(|(_, n, a)| n == "hoi4_army_move" && on_quiet(a))
            .map(|x| x.0)
            .expect("the detachments");
        let sent = |from: GameHour, to: GameHour| -> usize {
            acts.iter()
                .filter(|(at, n, a)| {
                    *at >= from && *at < to && n == "hoi4_army_move" && on_quiet(a)
                })
                .map(|(_, _, a)| a["divisions"].as_array().map_or(0, Vec::len))
                .sum()
        };
        let (before, after) = (
            sent(first, first + window),
            sent(first + window, GameHour::MAX),
        );
        let whole = acts
            .iter()
            .filter(|(_, n, a)| n == "hoi4_army_move" && !a["divisions"].is_array())
            .count();
        let woke_for_force = m.state.gave_up.iter().any(|a| {
            text(&a["reason"])
                .strip_prefix("obliged:force:")
                .and_then(|s| s.split(':').next())
                .and_then(|s| s.parse::<i64>().ok())
                .is_some_and(|s| quiet.contains(&s))
        });
        // ITEM 4: a window without a state retaken may instead hold the quiet group by the
        // position finding (the force goes to the capital's group first)
        let held_by_position = m.state.gave_up.iter().any(|w| {
            w["rule"] == json!("own_soil_position")
                && w["evidence"]["held"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(ints)
                    .any(|s| quiet.contains(&s))
        });
        let failed = m.outcomes().iter().any(|o| {
            text(&o["id"]).starts_with("attack:") && text(&o["closed"]) == plan_oblige::FAILED
        });
        assert!(
            failed && whole == 0 && (after > before || woke_for_force || held_by_position),
            "failed row {failed}; whole-army moves {whole}; divisions sent into {quiet:?} in the \
             first window {before}, after it {after}; force wake {woke_for_force}\n{}\n{}\n{}",
            lines.join("\n"),
            errors.join("\n"),
            m.acts_said()
        );
        let (m, _, _) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &|m: &mut Moment| {
                l0d_setup(m);
                counted(m);
                m.plan["obliged"]["attack_ratio"] = json!(1000);
            },
            2 * DAY,
            LIVE_L0D_EVERY,
        );
        let held = held_states(&m);
        let acts = acts_at(&m);
        let fronts = acts
            .iter()
            .filter(|(_, n, a)| {
                n == "hoi4_army_front" && a["state_id"].as_i64().is_some_and(|s| held.contains(&s))
            })
            .count();
        let offensives = acts
            .iter()
            .filter(|(_, n, _)| n == "hoi4_army_offensive")
            .count();
        let wakes: Vec<&Value> = m
            .state
            .gave_up
            .iter()
            .filter(|a| text(&a["reason"]).starts_with("obliged:force:"))
            .collect();
        assert!(
            fronts > 0
                && offensives == 0
                && !wakes.is_empty()
                && wakes
                    .iter()
                    .all(|w| w["evidence"]["needed"].as_f64() > w["evidence"]["ours"].as_f64()),
            "fronts {fronts}, offensives {offensives}, wakes {wakes:?}\n{}",
            m.acts_said()
        );
    }

    /// REDESIGN D: every enemy-held own state gets one measured row at its measure time (its
    /// deadline after first sight), whether or not an order went out, from the state's control:
    /// here nothing changes in the recorded game, so every one of the 19 reads `still held`.
    #[test]
    fn d_every_enemy_held_state_is_measured_at_its_time() {
        let (m, _, _) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &|m: &mut Moment| {
                l0d_setup(m);
                m.plan["obliged"]["deadline_days"] = json!({"high": 1});
            },
            DAY + LIVE_L0D_EVERY,
            LIVE_L0D_EVERY,
        );
        let held = held_states(&m);
        let rows: Vec<Value> = m
            .outcomes()
            .into_iter()
            .filter(|o| text(&o["id"]).starts_with("soil:"))
            .collect();
        let measured: HashSet<i64> = rows
            .iter()
            .filter(|o| text(&o["closed"]) == "still held")
            .filter_map(|o| text(&o["subject"]).parse().ok())
            .collect();
        let missing: Vec<&i64> = held.iter().filter(|s| !measured.contains(s)).collect();
        assert!(
            missing.is_empty(),
            "no measured row for {missing:?}: {rows:?}"
        );
    }

    /// REDESIGN E (FRONT-ANSWERS.md, c9/bridge a0003111): the front tool's answers are acted on
    /// by their codes and fields: a front placed wider than asked (`Diverged` with
    /// `detail.front_cut`, or `Verified` with `detail.wider_than_asked`) carries the offensive;
    /// `front_not_offered` holds `data.own_facing_states` and moves in; `no_border` makes the
    /// state unreachable by land (no move, no offensive for it).
    #[test]
    fn e_the_front_tools_answers_are_acted_on_by_code_and_field() {
        let wide = |status: &str| {
            let mut d = json!({"army": "x", "orders": 2, "order_ids": [348, 52],
                "front_cut": {"asked": 9, "on_roots": 6, "uncovered": [101, 102, 103]}});
            if status == "Verified" {
                d["wider_than_asked"] = json!({"orders": [348], "span_states": [9, 53, 54, 64],
                    "span": 27, "why": "bound to the theatre front section"});
            }
            json!({"receipt": {"id": "r", "status": status, "version": 1,
                "action": {"kind": "army_front", "army": "x", "state_id": 64, "from_state": null},
                "detail": d}, "stage": "verified"})
        };
        for status in ["Diverged", "Verified"] {
            let (m, _, _) = ticks_filled(
                "live-c9r-l0d/1940.09.01.01",
                &|m: &mut Moment| {
                    l0d_setup(m);
                    counted(m);
                    m.tools.answers.borrow_mut().insert(
                        "hoi4_army_front".into(),
                        (0..40).map(|_| wide(status)).collect(),
                    );
                    // GATES AUDIT D6 (coordinator 9, 10 Dec): with plain answers an offensive
                    // goes anyway; here the first one is refused for want of a parent, so only
                    // an offensive hung under the wide front's own order carries it
                    m.tools.refuse.borrow_mut().insert(
                        "hoi4_army_offensive".into(),
                        vec![Error::new("plan_parent_unknown", "no parent front")],
                    );
                },
                2 * DAY,
                LIVE_L0D_EVERY,
            );
            let hung: Vec<Value> = m
                .tools
                .sent("hoi4_army_offensive")
                .into_iter()
                .filter(|a| a["parent_order"] == json!(348) || a["parent_order"] == json!(52))
                .collect();
            assert!(
                !hung.is_empty(),
                "{status} wider front: no offensive under its order\n{}",
                m.acts_said()
            );
        }
        let refusal = |code: &'static str, facing: Value| {
            move |m: &mut Moment| {
                l0d_setup(m);
                counted(m);
                let held = held_states(m);
                m.tools.refuse.borrow_mut().insert(
                    "hoi4_army_front".into(),
                    (0..400)
                        .map(|_| {
                            Error::new(code, "for people only").with_data(json!({"state": held[0],
                                "controller": "POL", "player": "GER",
                                "own_facing_states": facing.clone(),
                                "highlighted_points_clicked": 3}))
                        })
                        .collect(),
                );
            }
        };
        let (m, _, _) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &refusal("front_not_offered", json!([59, 60])),
            2 * DAY,
            LIVE_L0D_EVERY,
        );
        let acts = m.tools.acts.borrow();
        let front = acts
            .iter()
            .position(|(n, _)| n == "hoi4_army_front")
            .expect("a front");
        let after = &acts[front + 1..];
        assert!(
            after.first().is_some_and(
                |(n, a)| n == "hoi4_army_area_defense" && a["states"] == json!([59, 60])
            ) && after.iter().any(|(n, a)| {
                n == "hoi4_army_move"
                    && a["state_id"] == acts[front].1["state_id"]
                    && a["divisions"].is_array()
            }),
            "front_not_offered:\n{}",
            m.acts_said()
        );
        drop(acts);
        // no_border: no offensive on the state; a sized detachment tests the land route (a
        // front's border is no proof the state is out of reach: w15b's East Prussia moves were
        // Verified after no_border fronts); only when the moves are refused too is it unreachable
        let (m, _, _) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &|m: &mut Moment| {
                refusal("no_border", json!([]))(m);
                m.tools.refuse.borrow_mut().insert(
                    "hoi4_army_move".into(),
                    (0..400)
                        .map(|_| Error::new("no_path", "no land path"))
                        .collect(),
                );
            },
            2 * DAY,
            LIVE_L0D_EVERY,
        );
        let fronts = m.tools.sent("hoi4_army_front");
        let first = fronts[0]["state_id"].as_i64().unwrap();
        let unreachable = m
            .state
            .oblige
            .unreachable
            .keys()
            .copied()
            .collect::<Vec<_>>();
        let acts = m.tools.acts.borrow();
        let offensives = acts
            .iter()
            .filter(|(n, a)| n == "hoi4_army_offensive" && a["state_id"].as_i64() == Some(first))
            .count();
        let whole = acts
            .iter()
            .filter(|(n, a)| n == "hoi4_army_move" && !a["divisions"].is_array())
            .count();
        assert!(
            !unreachable.is_empty() && offensives == 0 && whole == 0,
            "no_border: unreachable {unreachable:?}, offensives on {first}: {offensives}, whole \
             army moves {whole}\n{}",
            m.acts_said()
        );
    }

    /// The divisions each army had in the moment's division list (`hoi4_supply`).
    fn divisions_of(m: &Moment) -> HashMap<String, usize> {
        let mut out: HashMap<String, usize> = HashMap::new();
        for (t, a, body) in &m.tools.reads {
            if t == "hoi4_supply" && a["summary"] == json!(false) {
                for d in list(body, "divisions") {
                    *out.entry(text(&d["army"]).to_string()).or_default() += 1;
                }
                break;
            }
        }
        out
    }

    /// F26 (w15a, the 1939 bed: 763 held by Poland with no unit in it; the executor saw 2.6
    /// enemy divisions spread from the border rows, judged it defended, and after the refused
    /// offensive moved all 24 divisions of Armee Nord into 763; state 5 behind it fell again):
    /// a state whose rows carry no count of enemy divisions gets a detachment of named
    /// divisions, never a front, an offensive or a whole army; every army keeps its holding
    /// share (at least half its divisions) on its own front.
    #[test]
    fn f26_an_uncounted_enemy_held_state_gets_a_detachment_and_the_army_keeps_its_front() {
        let (m, lines, errors) = ticks_filled(
            "live-w15a/1939.05.09.07",
            &|m: &mut Moment| {
                let g = synthetic_graph(m);
                m.tools
                    .reads
                    .push(("hoi4_province_graph".into(), json!({}), g));
            },
            2 * DAY,
            LIVE_L0D_EVERY,
        );
        let held = held_states(&m);
        assert!(held.contains(&763), "763 not held in the fixture: {held:?}");
        let acts = acts_at(&m);
        let on_held = |a: &Value| a["state_id"].as_i64().is_some_and(|s| held.contains(&s));
        let whole: Vec<&Value> = acts
            .iter()
            .filter(|(_, n, a)| n == "hoi4_army_move" && !a["divisions"].is_array())
            .map(|x| &x.2)
            .collect();
        let attacks: Vec<&Value> = acts
            .iter()
            .filter(|(_, n, a)| {
                (n == "hoi4_army_front" || n == "hoi4_army_offensive") && on_held(a)
            })
            .map(|x| &x.2)
            .collect();
        let into_763 = acts.iter().any(|(_, n, a)| {
            n == "hoi4_army_move" && a["state_id"] == json!(763) && a["divisions"].is_array()
        });
        let size = divisions_of(&m);
        let mut gave: HashMap<String, usize> = HashMap::new();
        for (_, n, a) in &acts {
            if n == "hoi4_army_move" && on_held(a) {
                *gave.entry(text(&a["army"]).to_string()).or_default() +=
                    a["divisions"].as_array().map_or(usize::MAX / 4, Vec::len);
            }
        }
        let stripped: Vec<(&String, &usize)> = gave
            .iter()
            .filter(|(a, n)| **n * 2 > size.get(*a).copied().unwrap_or(0))
            .collect();
        assert!(
            into_763 && whole.is_empty() && attacks.is_empty() && stripped.is_empty(),
            "detachment into 763 {into_763}; whole-army moves {whole:?}; fronts or offensives \
             on held states {attacks:?}; armies stripped past their holding share {stripped:?} \
             (sizes {size:?})\n{}\n{}\n{}",
            lines.join("\n"),
            errors.join("\n"),
            m.acts_said()
        );
    }

    /// F27b (w15b: six of seven pocket offensives refused plan_parent_unknown because the
    /// in-process front made two roots, and each of those armies was then moved whole into
    /// enemy-held 64): with the run's own answers recorded (`answers.json`), a refused
    /// offensive is sent once more under the army's front (`parent_order` from the refusal's
    /// plan or the front's roots); when that is refused too, a detachment of named divisions
    /// moves in (the army keeps its holding share), else the front holds and the player is
    /// woken. Never a whole-army move, never an execute after a refused offensive.
    #[test]
    fn f27b_a_refused_offensive_is_retried_under_its_front_then_a_detachment_never_a_whole_army() {
        let refused_live: Vec<String> = {
            let raw = read_json(&fixture("live-c9r-l0d/1940.09.01.01", "answers.json"));
            raw["hoi4_army_offensive"]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, q)| q[0].get("error").is_some())
                .map(|(a, _)| a.clone())
                .collect()
        };
        let (m, lines, errors) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &|m: &mut Moment| {
                l0d_setup(m);
                counted(m);
            },
            2 * DAY,
            LIVE_L0D_EVERY,
        );
        let acts = m.tools.acts.borrow();
        let mut missing = Vec::new();
        for a in &refused_live {
            let first = acts.iter().position(|(n, x)| {
                n == "hoi4_army_offensive"
                    && text(&x["army"]) == a
                    && x.get("parent_order").is_none()
            });
            if let Some(i) = first {
                let retried = acts[i + 1..].iter().any(|(n, x)| {
                    n == "hoi4_army_offensive"
                        && text(&x["army"]) == a
                        && x["parent_order"].as_i64().is_some()
                });
                if !retried {
                    missing.push(a.clone());
                }
            }
        }
        let whole = acts
            .iter()
            .filter(|(n, a)| n == "hoi4_army_move" && !a["divisions"].is_array())
            .count();
        let tried = acts
            .iter()
            .filter(|(n, x)| {
                n == "hoi4_army_offensive" && refused_live.iter().any(|a| text(&x["army"]) == a)
            })
            .count();
        assert!(
            tried > 0 && missing.is_empty() && whole == 0,
            "offensives of the live-refused armies {tried}; refused and never retried under \
             their front: {missing:?}; whole-army moves {whole}\n{}\n{}\n{}",
            lines.join("\n"),
            errors.join("\n"),
            m.acts_said()
        );
        drop(acts);
        // every offensive refused, the retry too: a detachment within the holding share, or
        // the front holds and the player is woken; no execute, no whole army
        let (m, _, _) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &|m: &mut Moment| {
                l0d_setup(m);
                counted(m);
                m.tools.refuse.borrow_mut().insert(
                    "hoi4_army_offensive".into(),
                    (0..400)
                        .map(|_| Error::new("plan_parent_unknown", "name parent_order"))
                        .collect(),
                );
            },
            2 * DAY,
            LIVE_L0D_EVERY,
        );
        let size = divisions_of(&m);
        let acts = m.tools.acts.borrow();
        let whole = acts
            .iter()
            .filter(|(n, a)| n == "hoi4_army_move" && !a["divisions"].is_array())
            .count();
        let executes = acts
            .iter()
            .filter(|(n, a)| n == "hoi4_army_plan" && a["execute"] == json!(true))
            .count();
        // (distinct divisions: F33 (b) sends a move again once when its effect is absent)
        let mut ids: HashMap<String, HashSet<String>> = HashMap::new();
        for (n, a) in acts.iter() {
            if n == "hoi4_army_move" {
                ids.entry(text(&a["army"]).to_string())
                    .or_default()
                    .extend(strings(a, "divisions"));
            }
        }
        let gave: HashMap<String, usize> = ids.into_iter().map(|(a, d)| (a, d.len())).collect();
        let stripped: Vec<(&String, &usize)> = gave
            .iter()
            .filter(|(a, n)| **n * 2 > size.get(*a).copied().unwrap_or(0))
            .collect();
        let woke = m
            .state
            .gave_up
            .iter()
            .any(|w| text(&w["reason"]).starts_with("obliged:force:"));
        let detached = gave.values().any(|n| *n > 0);
        assert!(
            whole == 0 && executes == 0 && stripped.is_empty() && (detached || woke),
            "whole-army moves {whole}; executes {executes}; stripped {stripped:?}; detachments \
             {detached}; force wake {woke}\n{}",
            m.acts_said()
        );
    }

    /// F27a (w15b: the d10.21 escalation held all 16 states, 78.3 enemy divisions seen against
    /// 23 of ours, and no force wake reached the player: its reason `obliged:force:<lead>`
    /// equalled the d0.62 hold's on the same lead state). D18 (coordinator 9, 10 Dec): a group
    /// that only holds escalates when its window ends still enemy-held; D19: the ladder is finite
    /// and a wake is sent again only when the facts changed. On the l0d bed (attack ratio 1000:
    /// every group holds; window one day), over six game days: the held states escalate by
    /// themselves (no level written by the test), never past the ladder's top; the run loop
    /// delivers each group's hold once on the same facts (no wake a day per level); then a new
    /// own state lost (the count of lost states, a fact) delivers the lead's hold again.
    #[test]
    fn f27a_a_held_group_escalates_and_wakes_again_only_on_new_facts() {
        let (mut m, _, _) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &|m: &mut Moment| {
                l0d_setup(m);
                counted(m);
                m.plan["obliged"]["attack_ratio"] = json!(1000);
                m.plan["obliged"]["attack_window_days"] = json!(1);
            },
            DAY,
            LIVE_L0D_EVERY,
        );
        // GATES AUDIT C2: the wakes are what the run loop delivers (deliver_wakes)
        let force = |w: &Value| text(&w["reason"]).starts_with("obliged:force:");
        let mut delivered: Vec<Value> = deliver_wakes(&mut m.state)
            .into_iter()
            .filter(force)
            .collect();
        assert!(
            !delivered.is_empty(),
            "no force wake delivered at the first hold"
        );
        let held = held_states(&m);
        let lead = |w: &Value| w["evidence"]["group"][0].as_i64();
        let leads: HashSet<i64> = delivered.iter().filter_map(lead).collect();
        let mut top = 0u32;
        for _ in 0..6 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            delivered.extend(deliver_wakes(&mut m.state).into_iter().filter(force));
            top = top.max(
                held.iter()
                    .filter_map(|s| m.state.oblige.escalation.get(s))
                    .copied()
                    .max()
                    .unwrap_or(0),
            );
        }
        let rose = held
            .iter()
            .any(|s| m.state.oblige.escalation.get(s).is_some_and(|l| *l >= 1));
        // per lead, the facts of each delivered hold: a second on the same facts is a duplicate
        let mut seen: HashSet<String> = HashSet::new();
        let dupes: Vec<String> = delivered
            .iter()
            .map(|w| text(&w["reason"]).to_string())
            .filter(|r| !seen.insert(r.clone()))
            .collect();
        let levels: Vec<(Option<i64>, Value)> = delivered
            .iter()
            .map(|w| (lead(w), w["evidence"]["level"].clone()))
            .collect();
        // a new loss (a fact): one more own state taken by the enemy in the reads
        let before = delivered.len();
        let mut again: Vec<String> = Vec::new();
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.push(json!({"state_id": 999_001, "controller": "SOV",
                        "enemy_divisions": 1, "own_divisions": 0}));
                }
            }
        }
        for _ in 0..2 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            // (under a stuck position the held groups' hold is the position finding: its
            // `held` and `funded` groups name the leads, its reason the count of states lost)
            let named = |w: &Value| {
                w["rule"] == json!("own_soil_position")
                    && ["held", "funded"].iter().any(|k| {
                        list(&w["evidence"], k)
                            .iter()
                            .any(|g| g[0].as_i64().is_some_and(|l| leads.contains(&l)))
                    })
            };
            again.extend(
                deliver_wakes(&mut m.state)
                    .into_iter()
                    .filter(|w| {
                        (force(w) && lead(w).is_some_and(|l| leads.contains(&l))) || named(w)
                    })
                    .map(|w| text(&w["reason"]).to_string()),
            );
        }
        assert!(
            rose && top <= plan_oblige::LADDER_TOP && dupes.is_empty() && !again.is_empty(),
            "escalated by itself {rose} (highest {top}, top {}); duplicates {dupes:?}; \
             delivered (lead, level) {levels:?} ({before}); after a new loss {again:?}",
            plan_oblige::LADDER_TOP
        );
    }

    /// F27c (w15a: 763's measured rows said "no attacking order went out for it" after a
    /// detachment had retaken it; the order's attack record ended when it took ground): a
    /// measured row says what went out for its state from the orders the game took, also
    /// after the attack ended and the state was retaken.
    #[test]
    fn f27c_measured_rows_say_the_orders_that_went_out() {
        let (mut m, _, _) = ticks_filled(
            "live-c9r-l0d/1940.09.01.01",
            &|m: &mut Moment| {
                l0d_setup(m);
                m.plan["obliged"]["attack_window_days"] = json!(1);
                m.plan["obliged"]["deadline_days"] = json!({"high": 3});
            },
            DAY,
            LIVE_L0D_EVERY,
        );
        let quiet = quiet_group(&m);
        let ordered: HashSet<i64> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter_map(|a| a["state_id"].as_i64())
            .filter(|s| quiet.contains(s))
            .collect();
        assert!(!ordered.is_empty(), "no detachment into {quiet:?}");
        // the game gives the quiet group back (the detachments took it)
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"].as_i64().is_none_or(|s| !quiet.contains(&s)));
                }
            }
        }
        m.now += DAY + LIVE_L0D_EVERY;
        m.ticks(3 * DAY, LIVE_L0D_EVERY);
        let rows: Vec<Value> = m
            .outcomes()
            .into_iter()
            .filter(|o| text(&o["id"]).starts_with("soil:"))
            .filter(|o| {
                text(&o["subject"])
                    .parse::<i64>()
                    .is_ok_and(|s| ordered.contains(&s))
            })
            .collect();
        let wrong: Vec<&Value> = rows
            .iter()
            .filter(|o| {
                let e = text(&o["effect"]);
                !e.contains("ordered: move") || e.contains("no attacking order")
            })
            .collect();
        assert!(
            !rows.is_empty() && wrong.is_empty(),
            "rows of the ordered states {ordered:?}: {} rows; wrong text {wrong:?}",
            rows.len()
        );
    }

    /// Per lost group: its states and the hour of its first order or force wake.
    type FirstOrders = Vec<(Vec<i64>, Option<GameHour>)>;

    /// The w16 beds (c9 live, 10 Dec 2026, coordinator 00:40) as the run's executor met them:
    /// the province graph, the monitor's cut of its file (the first 60 open issues), and for
    /// each lost group the hour of its first attacking order (a move, front or offensive into
    /// one of its states) or of a force wake on it, None for neither.
    fn w16_first_orders(date: &str, hours: GameHour) -> (Moment, FirstOrders) {
        let (m, _, _) = ticks_filled(
            date,
            &|m: &mut Moment| {
                l0d_setup(m);
                let _ = std::fs::write(m.run_dir.join("overdue_next_hour.json"), r#"{"ids":[]}"#);
                monitor_cut(m);
                // a fresh executor: the plan's war flag is not yet set (F28: on the 1940 bed it
                // never was)
                m.state.war_active = false;
            },
            hours,
            LIVE_L0D_EVERY,
        );
        let held = held_states(&m);
        let groups = held_groups(&synthetic_graph(&m), &held);
        let acts = acts_at(&m);
        let out = groups
            .into_iter()
            .map(|g| {
                let order = acts
                    .iter()
                    .filter(|(_, n, a)| {
                        matches!(
                            n.as_str(),
                            "hoi4_army_move" | "hoi4_army_front" | "hoi4_army_offensive"
                        ) && a["state_id"].as_i64().is_some_and(|s| g.contains(&s))
                    })
                    .map(|x| x.0)
                    .chain(m.state.gave_up.iter().filter_map(|w| {
                        let on = ints(&w["evidence"]["group"]).iter().any(|s| g.contains(s));
                        (on && text(&w["reason"]).starts_with("obliged:force:"))
                            .then(|| w["evidence"]["hour"].as_i64())
                            .flatten()
                    }))
                    .min();
                (g, order)
            })
            .collect();
        (m, out)
    }

    /// D11 DEFAULT-FIRST (coordinator 00:40; F28: on the 1940 bed w16b no own-soil order went
    /// out until day 9.6, the duties waited as player offers; F32: the landing on 763 was first
    /// answered at day 2.9): on every w16 bed each lost group gets its first attacking order
    /// in the first tick that acts on own soil, the executor's default at once (the player is
    /// woken with what it did and may override afterwards); no offer that waits. A group the
    /// position finding holds (item 4: the whole force goes to groups before it) is answered
    /// by that finding.
    #[test]
    fn d11_every_lost_group_gets_its_default_order_at_the_first_tick() {
        let mut report = Vec::new();
        let mut late = Vec::new();
        for date in [
            "live-w16a/1939.05.09.12",
            "live-w16b/1940.09.01.03",
            "live-w16c/1939.05.20.22",
        ] {
            let (m, firsts) = w16_first_orders(date, 2 * DAY);
            let start = m.marks.first().map_or(m.now, |x| x.0);
            // ITEM 4: a group held by the position finding (the force goes elsewhere first) is
            // answered by that finding
            let held_by_position: Vec<i64> = m
                .state
                .gave_up
                .iter()
                .filter(|w| w["rule"] == json!("own_soil_position"))
                .flat_map(|w| {
                    w["evidence"]["held"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .flat_map(ints)
                        .collect::<Vec<_>>()
                })
                .collect();
            for (g, at) in &firsts {
                report.push(format!("{date} {g:?}: {:?}", at.map(|h| h - start)));
                if g.iter().any(|s| held_by_position.contains(s)) {
                    continue;
                }
                if at.is_none_or(|h| h > start) {
                    late.push(format!("{date} {g:?}"));
                }
            }
            // what was done by default is told at once, with the alternatives
            let told = m
                .state
                .gave_up
                .iter()
                .any(|w| text(&w["reason"]).starts_with("obliged:default:"));
            let waiting = m.state.oblige.offered.len();
            if !told || waiting > 0 {
                late.push(format!(
                    "{date}: default wake {told}, offers waiting {waiting}: {:?}",
                    m.state.oblige.offered.keys().collect::<Vec<_>>()
                ));
            }
        }
        eprintln!(
            "w16 first orders (game hours after the moment):\n{}",
            report.join("\n")
        );
        assert!(
            late.is_empty(),
            "late or no first order: {late:?}\n{}",
            report.join("\n")
        );
    }

    /// The w16 moment with the province graph and a fresh executor's war flag.
    fn w16_setup(m: &mut Moment) {
        l0d_setup(m);
    }

    /// Sets the `hoi4_wars` rows' enemy count of `state` in every recorded read.
    fn set_count(m: &mut Moment, state: i64, n: f64) {
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t != "hoi4_wars" {
                continue;
            }
            if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                for r in rows.iter_mut() {
                    if r["state_id"].as_i64() == Some(state) {
                        r["enemy_divisions"] = json!(n);
                    }
                }
            }
        }
    }

    /// F29 (w16b: the detachment moves toward threatened 50, 972 and 42 were refused
    /// invalid_arguments, "divisions takes a province_id"): every move of named divisions names a
    /// province of its state, on every path (retake and threatened); the gate's argument check
    /// (D12, `arg_check`) refuses any that does not.
    #[test]
    fn f29_every_move_of_named_divisions_names_a_province_of_its_state() {
        let (m, _, _) = ticks_filled(
            "live-w16b/1940.09.01.03",
            &w16_setup,
            2 * DAY,
            LIVE_L0D_EVERY,
        );
        let moves = m.tools.sent("hoi4_army_move");
        let named: Vec<&Value> = moves.iter().filter(|a| a["divisions"].is_array()).collect();
        // (the threatened path's moves: gate T1 on 1939.09.09.14, through the same check)
        assert!(
            !named.is_empty() && named.iter().all(|a| a["province_id"].as_i64().is_some()),
            "moves {moves:?}"
        );
    }

    /// F31 / D13 (w16a: after the detachment into 763 Polish units entered it, the count went
    /// 0 -> 6, and the next decision came at day 6.2 with no force wake): the count is read
    /// every tick; a change decides the group again in the next tick: a front, an offensive
    /// into a lost state of the group and the execute with the force the count needs, or the
    /// contact held and the player woken when that force is short.
    #[test]
    fn f31_a_count_that_jumps_decides_the_group_again_at_once() {
        let (mut m, _, _) = ticks_filled(
            "live-w16a/1939.05.09.12",
            &w16_setup,
            LIVE_L0D_EVERY,
            LIVE_L0D_EVERY,
        );
        let first = m.tools.acts.borrow().len();
        assert!(
            m.tools
                .sent("hoi4_army_move")
                .iter()
                .any(|a| a["state_id"] == json!(763) && a["divisions"].is_array()),
            "no detachment into 763 first"
        );
        set_count(&mut m, 763, 6.0);
        m.now += 2 * LIVE_L0D_EVERY;
        let at = m.now;
        m.ticks(0, LIVE_L0D_EVERY);
        let acts = m.tools.acts.borrow();
        let after = &acts[first..];
        let lost = held_states(&m);
        let offensive = after.iter().any(|(n, a)| {
            n == "hoi4_army_offensive" && a["state_id"].as_i64().is_some_and(|s| lost.contains(&s))
        });
        let front = after.iter().any(|(n, _)| n == "hoi4_army_front");
        let executed = after
            .iter()
            .any(|(n, a)| n == "hoi4_army_plan" && a["execute"] == json!(true));
        let woke = m.state.gave_up.iter().any(|w| {
            text(&w["reason"]).starts_with("obliged:force:")
                && w["evidence"]["hour"].as_i64() == Some(at)
        });
        // F36: a wake whose relief evidence names the choice (no front for an army that
        // cannot reach)
        let relief = m.state.gave_up.iter().any(|w| {
            text(&w["reason"]).starts_with("obliged:force:")
                && w["evidence"]["hour"].as_i64() == Some(at)
                && w["evidence"]["relief"]["choice"].is_string()
        });
        assert!(
            (front && offensive && executed) || (front && woke) || relief,
            "after the count 0 -> 6 at {at}: front {front}, offensive {offensive}, execute \
             {executed}, force wake {woke}\n{}",
            after
                .iter()
                .map(|(n, a)| format!("{n} {a}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    /// F32 (W/c9/live/l1bed, the landing: six Polish divisions on 763, hoi4_wars read 10
    /// there; first answer at day 2.9, Armee Nord's offensive into 188, and at day 8 a hold
    /// with 15 of ours against 4 counted and no wake): the landing is answered in the first
    /// tick by a front, an offensive into a lost state of its group and the execute; and an
    /// escalated attack with three times the counted enemy attacks (the base ratio decides
    /// attack or hold; the escalation only adds force).
    #[test]
    fn f32_a_landing_is_attacked_in_the_first_tick_and_a_3_to_1_escalation_attacks() {
        let (m, _, _) = ticks_filled("live-w16c/1939.05.20.22", &w16_setup, 0, LIVE_L0D_EVERY);
        let lost = held_states(&m);
        assert_eq!(lost, vec![763], "{lost:?}");
        let sent = |m: &Moment, tool: &str| m.tools.sent(tool);
        let offensives: Vec<Value> = sent(&m, "hoi4_army_offensive");
        assert!(
            !sent(&m, "hoi4_army_front").is_empty()
                && !offensives.is_empty()
                && offensives.iter().all(|a| a["state_id"] == json!(763))
                && sent(&m, "hoi4_army_plan")
                    .iter()
                    .any(|a| a["execute"] == json!(true)),
            "first tick: {}",
            m.acts_said()
        );
        // GATES AUDIT C3 (coordinator 9, 10 Dec): 4 counted; the first attack's window ends
        // without ground (nothing changes in the replay) and the executor escalates by itself;
        // at level 1 the attack runs on with at least 3 x 4 divisions committed by the orders
        // that reached the tools (the divisions of the armies given an offensive on 763, the
        // named moves onto it), and it is not held (no force wake at level 1)
        let (mut m, _, _) = ticks_filled(
            "live-w16c/1939.05.20.22",
            &|m: &mut Moment| {
                w16_setup(m);
                set_count(m, 763, 4.0);
                m.plan["obliged"]["attack_window_days"] = json!(1);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let mut from = None;
        for _ in 0..12 {
            if from.is_none() && m.state.oblige.escalation.get(&763) == Some(&1) {
                from = Some(m.tools.acts.borrow().len());
            }
            m.now += LIVE_L0D_EVERY;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        let roster = m
            .tools
            .reads
            .iter()
            .rev()
            .find(|(t, _, _)| t == "hoi4_armies")
            .map(|(_, _, b)| b.clone())
            .unwrap_or(Value::Null);
        let size = |a: &str| {
            list(&roster, "armies")
                .iter()
                .find(|r| text(&r["army"]) == a)
                .and_then(|r| r["division_count"].as_u64())
                .unwrap_or(0) as usize
        };
        let after = acts_from(&m, 0);
        let offended: HashSet<String> = after
            .iter()
            .filter(|(t, a)| t == "hoi4_army_offensive" && a["state_id"] == json!(763))
            .map(|(_, a)| text(&a["army"]).to_string())
            .collect();
        let committed: usize = offended.iter().map(|a| size(a)).sum::<usize>()
            + after
                .iter()
                .filter(|(t, a)| t == "hoi4_army_move" && a["state_id"] == json!(763))
                .map(|(_, a)| strings(a, "divisions").len())
                .sum::<usize>();
        let held_at_1 = m.state.gave_up.iter().any(|w| {
            text(&w["reason"]).starts_with("obliged:force:763:")
                && w["evidence"]["level"] == json!(1)
        });
        assert!(
            from.is_some() && committed >= 12 && !held_at_1,
            "escalated at {from:?}; committed {committed} by {offended:?}; held at level 1 \
             {held_at_1}\n{}",
            m.acts_said()
        );
    }

    /// The w17 beds (c9 live, 10 Dec 2026, coordinator 01:22) with the province graph and a
    /// fresh executor's war flag: w17a 1939.05.09.03 (5, 66, 67, 763 lost, no enemy counted),
    /// w17c 1939.05.20.22 (the landing: 10 Polish divisions counted on 763).
    const W17A: &str = "live-w17a/1939.05.09.03";
    const W17C: &str = "live-w17c/1939.05.20.22";

    /// Makes own state `state` enemy-held with `n` counted in every recorded `hoi4_wars` read
    /// and in the states read (the landing spreading to it).
    fn lose(m: &mut Moment, state: i64, n: f64) {
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t != "hoi4_wars" {
                continue;
            }
            if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                rows.retain(|r| r["state_id"].as_i64() != Some(state));
                rows.push(
                    json!({"state_id": state, "controller": "POL", "enemy_divisions": n,
                    "own_divisions": 0, "name": state.to_string()}),
                );
            }
            if let Some(rows) = body["threatened_own_states"].as_array_mut() {
                rows.retain(|r| r["state_id"].as_i64() != Some(state));
            }
        }
        if let Some(rows) = m.tools.states["states"].as_array_mut() {
            for r in rows.iter_mut() {
                if r["state_id"].as_i64() == Some(state) {
                    r["controller"] = json!("POL");
                }
            }
        }
    }

    /// Puts every division of `army` in state `s` in the division list read (`hoi4_supply`).
    fn place(m: &mut Moment, army: &str, s: i64) {
        for (t, a, body) in m.tools.reads.iter_mut() {
            if t != "hoi4_supply" || a["summary"] != json!(false) {
                continue;
            }
            for d in body["divisions"].as_array_mut().into_iter().flatten() {
                if d["army"] == json!(army) {
                    d["state_id"] = json!(s);
                }
            }
        }
    }

    /// The armies given a front, an offensive or an execute in `acts`.
    fn attacking_armies(acts: &[(String, Value)]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (n, a) in acts {
            let attack = matches!(n.as_str(), "hoi4_army_front" | "hoi4_army_offensive")
                || (n == "hoi4_army_plan" && a["execute"] == json!(true));
            let who = text(&a["army"]).to_string();
            if attack && !out.contains(&who) {
                out.push(who);
            }
        }
        out
    }

    /// F33 (a) (w17a: at d0.00 two named divisions of Armee Nord moved into empty 763, and 12 s
    /// later the idle-army step gave Armee Nord an area defence over [5], which takes every
    /// division of the army there; 763 stayed Polish with no enemy counted until H+108): no
    /// army-wide order that reaches the game (an area defence, a front, a whole-army move) takes
    /// back divisions an own-soil order sent away, unless it covers the state they were sent to
    /// (a front on their group is the attack on it).
    #[test]
    fn f33_an_army_wide_order_never_takes_back_a_detachment() {
        let (m, _, _) = ticks_filled(W17A, &w16_setup, DAY, LIVE_L0D_EVERY);
        let held = held_states(&m);
        let groups = held_groups(&synthetic_graph(&m), &held);
        let acts = m.tools.acts.borrow().clone();
        let mut out: Vec<(String, i64)> = Vec::new();
        let mut taken = Vec::new();
        for (n, a) in &acts {
            let army = text(&a["army"]).to_string();
            if n == "hoi4_army_move" && a["divisions"].is_array() {
                if let Some(s) = a["state_id"].as_i64() {
                    out.push((army, s));
                }
                continue;
            }
            let states: Vec<i64> = if n == "hoi4_army_area_defense" {
                ints(&a["states"])
            } else if n == "hoi4_army_front" || (n == "hoi4_army_move" && a["divisions"].is_null())
            {
                a["state_id"].as_i64().into_iter().collect()
            } else {
                continue;
            };
            for (who, to) in out.iter().filter(|(w, _)| *w == army) {
                let group: Vec<i64> = groups
                    .iter()
                    .find(|g| g.contains(to))
                    .cloned()
                    .unwrap_or_else(|| vec![*to]);
                let covers = if n == "hoi4_army_front" {
                    states.iter().any(|s| group.contains(s))
                } else {
                    states.contains(to)
                };
                if !covers {
                    taken.push(format!("{n} {a} after {who}'s detachment into {to}"));
                }
            }
        }
        assert!(
            !out.is_empty() && taken.is_empty(),
            "detachments {out:?}; taken back by: {taken:#?}"
        );
    }

    /// F33 (b) EFFECT CHECK (w17a: the Verified move was the end of the duty; nothing read where
    /// the two divisions went): a detachment whose divisions are neither in the state they were
    /// sent to nor nearer to it once its hours passed is sent again once, the cause recorded;
    /// absent again, the player is woken (obliged:effect:) and it is not sent a third time. (The
    /// replay's division list stands still: no division moves.)
    #[test]
    fn f33_an_order_without_its_effect_is_sent_again_once_then_escalated() {
        let (mut m, _, _) = ticks_filled(W17A, &w16_setup, 0, LIVE_L0D_EVERY);
        let first: Vec<Value> = m
            .tools
            .sent("hoi4_army_move")
            .into_iter()
            .filter(|a| a["divisions"].is_array())
            .collect();
        assert!(!first.is_empty(), "no detachment: {}", m.acts_said());
        for _ in 0..3 {
            m.now += DAY + LIVE_L0D_EVERY;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        let rows = m.outcomes();
        let sent = m.tools.sent("hoi4_army_move");
        let mut wrong = Vec::new();
        let mut absent = 0;
        for a in &first {
            let subject = format!("{}:{}", text(&a["army"]), a["state_id"]);
            let row = |c: &str| {
                rows.iter().any(|r| {
                    r["subject"] == json!(subject)
                        && r["closed"] == json!(c)
                        && r["cause"].is_string()
                })
            };
            let woke = m
                .state
                .gave_up
                .iter()
                .any(|w| w["reason"] == json!(format!("obliged:effect:{subject}")));
            let times = sent.iter().filter(|x| *x == a).count();
            let missing = row("effect_absent");
            absent += usize::from(missing);
            let want = if missing { 2 } else { 1 };
            if times != want || missing != (woke && row("escalated")) {
                wrong.push(format!(
                    "{subject}: sent {times}, absent {missing}, woken {woke}"
                ));
            }
        }
        assert!(
            absent > 0 && wrong.is_empty(),
            "{wrong:?}\n{:?}",
            rows.iter()
                .filter(|r| text(&r["id"]).starts_with("effect:"))
                .map(|r| text(&r["effect"]).to_string())
                .collect::<Vec<_>>()
        );
    }

    /// F34 (c) ONE OPERATION PER LOST GROUP (w17c: the count on 763 read 10, 9, 5, 7, 6 and each
    /// change ended the attack and sent the next free army: Armee Nord, Pommern, Süd, Mitte, one
    /// per tick, two of them into 188): an operation whose committed force meets the need at the
    /// new count runs on with no army added, and a group that grows (188 lost) joins it.
    #[test]
    fn f34_one_operation_per_lost_group_adds_no_army_while_its_force_carries_it() {
        let (mut m, _, _) = ticks_filled(W17C, &w16_setup, 0, LIVE_L0D_EVERY);
        let first = attacking_armies(&m.tools.acts.borrow());
        assert_eq!(first.len(), 1, "first tick: {}", m.acts_said());
        let from = m.tools.acts.borrow().len();
        for n in [9.0, 5.0, 7.0, 6.0] {
            set_count(&mut m, 763, n);
            m.now += LIVE_L0D_EVERY;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        lose(&mut m, 188, 1.0);
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let later = attacking_armies(&m.tools.acts.borrow()[from..]);
        let added: Vec<&String> = later.iter().filter(|a| !first.contains(a)).collect();
        let op: Vec<String> = m
            .state
            .oblige
            .attacks
            .values()
            .map(|a| {
                format!(
                    "{} {:?} {:?} {:.0}/{:.0}",
                    a.kind, a.states, a.armies, a.ours, a.counted
                )
            })
            .collect();
        let one = m.state.oblige.attacks.len() == 1
            && m.state.oblige.attacks.values().all(|a| {
                a.kind == "offensive" && a.states.contains(&763) && a.armies.contains(&first[0])
            });
        assert!(
            added.is_empty() && one,
            "armies added {added:?}; operations {op:?}\n{}",
            m.acts_said()
        );
    }

    /// F34 (d)/(e) (w17c d2.58: "hold, 6 enemy, 4 ours", judged on Panzergruppe Ost alone
    /// while about 96 divisions had attack orders there, and no force wake): attack or hold is
    /// judged on the committed plus the free force, so a count the committed army no longer
    /// meets adds only what is lacking (one army); a count no force meets holds, the committed
    /// armies stop with it, and the hold's force wake carries the numbers, quoted in its outcome.
    #[test]
    fn f34_attack_or_hold_counts_the_committed_force_and_every_hold_wakes() {
        // (F36: only force that can reach counts: Armee Pommern stands beside 763 here)
        let (mut m, _, _) = ticks_filled(
            W17C,
            &|m: &mut Moment| {
                w16_setup(m);
                place(m, "Armee Pommern", 5);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let first = attacking_armies(&m.tools.acts.borrow());
        let from = m.tools.acts.borrow().len();
        // 13 counted need 26: the committed 24 lack 2, one more army
        set_count(&mut m, 763, 13.0);
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let added: Vec<String> = attacking_armies(&m.tools.acts.borrow()[from..])
            .into_iter()
            .filter(|a| !first.contains(a))
            .collect();
        assert_eq!(added.len(), 1, "added {added:?}\n{}", m.acts_said());
        // 200 counted: no force meets it
        let from = m.tools.acts.borrow().len();
        set_count(&mut m, 763, 200.0);
        m.now += LIVE_L0D_EVERY;
        let at = m.now;
        m.ticks(0, LIVE_L0D_EVERY);
        let acts = m.tools.acts.borrow()[from..].to_vec();
        let stopped = acts
            .iter()
            .filter(|(n, a)| n == "hoi4_army_plan" && a["execute"] == json!(false))
            .count();
        let wake = m.state.gave_up.iter().find(|w| {
            text(&w["reason"]).starts_with("obliged:force:")
                && w["evidence"]["hour"].as_i64() == Some(at)
        });
        let ours = wake
            .and_then(|w| w["evidence"]["ours"].as_f64())
            .unwrap_or(0.0);
        let quoted = m.outcomes().iter().any(|r| {
            r["hour"].as_i64() == Some(at)
                && text(&r["reason"]).contains("hold")
                && text(&r["reason"]).contains("force wake obliged:force:")
        });
        assert!(
            stopped >= 2 && ours >= 48.0 && quoted,
            "committed stopped {stopped}, wake ours {ours} (48 committed), quoted {quoted}\n{}",
            acts.iter()
                .map(|(n, a)| format!("{n} {a}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    /// F34 (f) (w17a: Panzergruppe Nord 15 against 1 counted took nothing of 763 in 120 game
    /// hours): an attack sized 2:1 or better that took no ground in its window is a finding with
    /// the data the executor reads: each army's plan_executing and divisions on the line, the
    /// battles in the group and its line, and the reads it lacks.
    #[test]
    fn f34_a_two_to_one_attack_without_ground_is_a_finding_with_data() {
        let (mut m, _, _) = ticks_filled(W17C, &w16_setup, 0, LIVE_L0D_EVERY);
        assert!(m
            .state
            .oblige
            .attacks
            .values()
            .any(|a| a.kind == "offensive"));
        m.now += plan_oblige::attack_window(&m.plan) + LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let rows = m.outcomes();
        let finding = rows.iter().find(|r| r["closed"] == json!("finding"));
        let data = finding.map(|r| r["data"].clone()).unwrap_or(Value::Null);
        assert!(
            data["armies"].as_object().is_some_and(|a| a
                .values()
                .all(|v| v.get("plan_executing").is_some() && v["on_line"].is_i64()))
                && data["battles"].is_array()
                && data["missing"].is_array()
                && data["orders"].is_object(),
            "finding {finding:?}"
        );
    }

    /// The w18 beds (c9 live, 10 Dec 2026, coordinator 02:20): w18a 1939.05.09.03 and w18b
    /// 1939.05.20.22 with the map's real province graph and the beds' daily reads (day/).
    const W18A: &str = "live-w18a/1939.05.09.03";
    const W18B: &str = "live-w18b/1939.05.20.22";

    /// The bed's read of game day `day` (`day/<day>_{supply,armies,battles}.json`) becomes the
    /// moment's division list, army list and battles.
    fn day(m: &mut Moment, date: &str, day: &str) {
        let read = |k: &str| read_json(&fixture(date, &format!("day/{day}_{k}.json")));
        m.tools.reads.retain(|(t, _, _)| {
            !matches!(t.as_str(), "hoi4_supply" | "hoi4_armies" | "hoi4_battles")
        });
        m.tools.reads.push((
            "hoi4_supply".into(),
            json!({"summary": false}),
            read("supply"),
        ));
        m.tools
            .reads
            .push(("hoi4_armies".into(), json!({}), read("armies")));
        m.tools
            .reads
            .push(("hoi4_battles".into(), json!({}), read("battles")));
        // the bed's own army_state read when the day carries it (organisation per division)
        let st = fixture(date, &format!("day/{day}_army_state.json"));
        if st.exists() {
            m.tools.reads.retain(|(t, _, _)| t != "hoi4_army_state");
            m.tools
                .reads
                .push(("hoi4_army_state".into(), json!({}), read_json(&st)));
        }
    }

    fn w18_setup(m: &mut Moment) {
        // as live: the orders are answered with the server's own samples (coordinator 9, 07:47)
        m.tools.as_live.set(true);
    }

    /// `w18_setup` with the strike sent onto the victory point itself: no staging, no sizing by
    /// the battle, no containment. GATES AUDIT (coordinator 9, 10 Dec: the live setup is the
    /// default, with the reason where a bed differs): the F36 sizing gates and the not-moved
    /// re-send measure the strike's own size and moves onto 6332, which staging (moves onto the
    /// entry provinces), battle sizing (the battle's room, not the 2:1 need) and screens (taken
    /// before the strike) would each change; staging, sizing and containment have gates of
    /// their own (F40 a, F43, F49, containment_*).
    fn w18_unstaged(m: &mut Moment) {
        w18_setup(m);
        m.plan["obliged"]["staging_hours"] = json!(0);
        m.plan["obliged"]["size_by_battle"] = json!(false);
        m.plan["obliged"]["screen_per_state"] = json!(0);
    }

    fn effect_rows(m: &Moment, subject: &str) -> Vec<Value> {
        m.outcomes()
            .into_iter()
            .filter(|r| r["subject"] == json!(subject) && text(&r["id"]).starts_with("effect:"))
            .collect()
    }

    /// F35 (w18a: the two detached divisions stood in 763 from day 1, on 3384 and 281, no enemy
    /// and no battle there, and 763 stayed Polish ten days: nobody went to its victory point
    /// 6332; the effect check said "the effect shows" because they stood in the state): a retake
    /// is sent to the state's victory point first, and its effect is control: divisions standing
    /// in a state that is still the enemy's are never "the effect seen".
    #[test]
    fn f35_a_retake_goes_to_the_victory_point_and_its_effect_is_control() {
        let (mut m, _, _) = ticks_filled(
            W18A,
            &|m: &mut Moment| {
                w18_setup(m);
                day(m, W18A, "d1");
            },
            0,
            LIVE_L0D_EVERY,
        );
        let into: Vec<Value> = m
            .tools
            .sent("hoi4_army_move")
            .into_iter()
            .filter(|a| a["divisions"].is_array() && a["state_id"] == json!(763))
            .collect();
        assert!(
            !into.is_empty() && into.iter().all(|a| a["province_id"] == json!(6332)),
            "moves into 763: {into:?}"
        );
        let subject = format!("{}:763", text(&into[0]["army"]));
        // the bed's day 9: they stand on 3384 and 281, 763 still Polish
        day(&mut m, W18A, "d9");
        for _ in 0..2 {
            m.now += DAY + LIVE_L0D_EVERY;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        let rows = effect_rows(&m, &subject);
        let seen = rows.iter().any(|r| r["closed"] == json!("effect_seen"));
        let told = rows.iter().any(|r| r["cause"].is_string());
        assert!(!seen && told, "{subject}: {rows:#?}");
    }

    /// F35: a detachment standing on the victory point of a state still the enemy's after its
    /// window is sent on to the state's next province the enemy controls.
    #[test]
    fn f35_a_detachment_in_a_state_still_lost_is_sent_on_to_its_next_enemy_province() {
        let (mut m, _, _) = ticks_filled(
            W18A,
            &|m: &mut Moment| {
                w18_setup(m);
                day(m, W18A, "d1");
            },
            0,
            LIVE_L0D_EVERY,
        );
        let first = m
            .tools
            .sent("hoi4_army_move")
            .into_iter()
            .find(|a| a["divisions"].is_array() && a["state_id"] == json!(763))
            .expect("a detachment into 763");
        let ids = strings(&first, "divisions");
        for (t, a, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_supply" && a["summary"] == json!(false) {
                for d in body["divisions"].as_array_mut().into_iter().flatten() {
                    if ids.contains(&text(&d["id"]).to_string()) {
                        d["province_id"] = first["province_id"].clone();
                        d["state_id"] = json!(763);
                    }
                }
            }
        }
        m.now += DAY + LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let on: Vec<Value> = m
            .tools
            .sent("hoi4_army_move")
            .into_iter()
            .filter(|a| strings(a, "divisions") == ids && a["province_id"] != first["province_id"])
            .collect();
        let rows = effect_rows(&m, &format!("{}:763", text(&first["army"])));
        assert!(
            on.iter().all(|a| a["state_id"] == json!(763))
                && !on.is_empty()
                && rows.iter().any(|r| r["closed"] == json!("sent_on")),
            "sent on {on:?}; rows {rows:#?}"
        );
    }

    /// The provinces of `states` and those bordering them (the test's own reading of the graph).
    fn contact_of(graph: &Value, states: &[i64]) -> HashSet<i64> {
        let mut out = HashSet::new();
        for r in list(graph, "provinces") {
            if r["state_id"].as_i64().is_some_and(|s| states.contains(&s)) {
                out.extend(r["province"].as_i64());
                out.extend(
                    list(r, "borders")
                        .iter()
                        .filter_map(|b| b["province"].as_i64()),
                );
            }
        }
        out
    }

    /// Bed L3 (c9/live/l3bed, reads of w23l3 at 1939.05.09.03 on the same 1939 save): state 61
    /// lost to a landing (6 Polish divisions), own states 56 to 63 as read (59 and 62 border 61
    /// and hold no division of ours), the army list with Armee West Nord's standing area
    /// defence 40 over [56, 57, 58, 909], the reach read of 61.
    /// The L3 bed REDUCED: the fixture positions with 61 Polish, but staging off and every
    /// division's plan order 0 (the configuration no live binary runs since bridge eab51ae3);
    /// only for a test that says why it isolates one rule.
    fn w23l3_reduced(m: &mut Moment) {
        w18_setup(m);
        m.plan["obliged"]["screen_per_state"] = Value::Null;
        day(m, W18B, "w23l3_d0");
        let f = |k: &str| read_json(&fixture(W18B, &format!("day/w23l3_{k}.json")));
        let wars = f("wars");
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                *body = wars.clone();
            }
        }
        m.tools
            .reads
            .push(("hoi4_reach".into(), json!({"state_id": 61}), f("reach_61")));
        for st in [56, 59, 60, 61, 62, 63] {
            let mut row = f(&format!("state_{st}"))["states"][0].clone();
            if st == 61 {
                row["controller"] = json!("POL");
                for p in row["provinces"].as_array_mut().into_iter().flatten() {
                    p["controller"] = json!("POL");
                }
                for v in row["victory_points"].as_array_mut().into_iter().flatten() {
                    v["controller"] = json!("POL");
                }
            }
            if let Some(rows) = m.tools.states["states"].as_array_mut() {
                rows.retain(|r| r["state_id"] != json!(st));
                rows.push(row);
            }
        }
    }

    /// F50 (coordinator 9, 06:23; w24e1/e2: Armee West Nord staged on 9388, which it reaches
    /// only through 61): each giving army attacks from its own direction over own ground. On L3
    /// Armee West Nord, standing on 11331, attacks 11305 from 9320 and 11331 (not 321 from
    /// 9388); standing in 62 it attacks 321 from 9388; standing on enemy-held 293 it reaches no
    /// province touching the enemy over own ground: a finding, and it does not give.
    #[test]
    fn f50_each_army_attacks_from_its_own_direction_over_own_ground() {
        let run = |at: Option<(i64, i64)>| {
            let (m, _, _) = ticks_filled(
                W18B,
                &move |m: &mut Moment| {
                    w23l3_west_gives(m);
                    if let Some((p, st)) = at {
                        // the reach read of the moment: its way from 293, all enemy-held
                        for (t, _, body) in m.tools.reads.iter_mut() {
                            if t != "hoi4_reach" || p != 293 {
                                continue;
                            }
                            for s in body["states"].as_array_mut().into_iter().flatten() {
                                for r in s["armies"].as_array_mut().into_iter().flatten() {
                                    if r["army"] == json!("Armee West Nord") {
                                        r["path"]["provinces"] = json!([293, 321]);
                                    }
                                }
                            }
                        }
                        set_rows(m, &|d| {
                            if d["army"] == json!("Armee West Nord") {
                                d["province_id"] = json!(p);
                                d["state_id"] = json!(st);
                            }
                        });
                    }
                },
                0,
                LIVE_L0D_EVERY,
            );
            let onto: Vec<(String, i64)> = m
                .tools
                .sent("hoi4_army_move")
                .iter()
                .filter(|a| a["state_id"] == json!(61))
                .map(|a| (origin_army(&m, a), a["province_id"].as_i64().unwrap_or(0)))
                .collect();
            let line: String = m
                .outcomes()
                .iter()
                .map(|r| text(&r["reason"]).to_string())
                .filter(|r| r.contains("own soil 61: strike"))
                .collect();
            (onto, line)
        };
        let (onto, line) = run(None);
        assert!(
            onto == vec![("Armee West Nord".to_string(), 11305)]
                && line.contains("Armee West Nord -> 11305 from [9320, 11331]"),
            "{onto:?}\n{line}"
        );
        let (onto, line) = run(Some((3340, 62)));
        assert!(
            onto.iter()
                .any(|x| *x == ("Armee West Nord".to_string(), 321))
                && line.contains("Armee West Nord -> 321 from [9388]"),
            "{onto:?}\n{line}"
        );
        // (West Nord the only giver: D17 (a) asks the front armies first, and with them
        // giving it is never asked)
        let (onto, line) = run(Some((293, 61)));
        assert!(
            !onto.iter().any(|(a, _)| a == "Armee West Nord")
                && line.contains("finding: Armee West Nord reaches no province touching the enemy"),
            "{onto:?}\n{line}"
        );
    }

    /// F51 PATH (coordinator 9, 06:23; w24a: nine sequel divisions fought at 11276 on day 8 and
    /// still headed for 3258 on day 10): on L3 the strike's divisions fight at 9294 on day 1 on
    /// their way to 11305: a row "fights at 9294 on the way to 11305" with the battle's engaged
    /// and reserve, no re-send. Then, out of battle, held off their standing order (the move's
    /// hold), they neither fight nor come nearer: after `obliged.recall_hours` one re-send, after
    /// as long again a finding with a wake, and nothing more.
    #[test]
    fn f51_a_strike_stalled_on_its_path_fights_for_a_step_or_is_resent_once_then_a_finding() {
        let (mut m, _, _) = ticks_filled(W18B, &w23l3_west_gives, 0, LIVE_L0D_EVERY);
        let struck: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["state_id"] == json!(61))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        let onto: Vec<i64> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["state_id"] == json!(61))
            .filter_map(|a| a["province_id"].as_i64())
            .collect();
        for d in &struck {
            m.state
                .oblige
                .unassigned
                .insert(d.clone(), ("Armee West Nord".into(), 40));
        }
        let battle = |on: bool| {
            if on {
                json!({"list": [{"province": 9294, "our_side": "attacker",
                    "attacker": {"engaged_ids": &struck[..8], "reserve_ids": &struck[8..]},
                    "defender": {"engaged_ids": ["x"], "reserve_ids": []}}]})
            } else {
                json!({"list": []})
            }
        };
        let before = m.tools.acts.borrow().len();
        let mut again_by_day = Vec::new();
        for day in 1..=5 {
            let fight = day == 1;
            set_rows(&mut m, &|d: &mut Value| {
                if struck.contains(&text(&d["id"]).to_string()) {
                    d["province_id"] = json!(11331);
                    d["state_id"] = json!(58);
                    d["moving_to"] = json!(11305);
                    d["in_combat"] = json!(fight);
                }
            });
            let b = battle(fight);
            for (t, _, body) in m.tools.reads.iter_mut() {
                if t == "hoi4_battles" {
                    *body = b.clone();
                }
            }
            let at = m.tools.acts.borrow().len();
            m.now += DAY;
            m.ticks(0, LIVE_L0D_EVERY);
            again_by_day.push(
                m.tools.acts.borrow()[at..]
                    .iter()
                    .filter(|(t, a)| {
                        t == "hoi4_army_move"
                            && strings(a, "divisions").iter().any(|d| struck.contains(d))
                    })
                    .count(),
            );
        }
        let rows = m.outcomes();
        let said = |o: &str| -> Vec<String> {
            rows.iter()
                .filter(|r| r["closed"] == json!(o))
                .map(|r| text(&r["effect"]).to_string())
                .collect()
        };
        let fights = said("fights_on_the_way");
        // (the replay does not walk the screens onto their provinces: their own stall rows are
        // not this test's; only the struck divisions' rows count)
        let stalled: Vec<String> = said("strike_stalled")
            .into_iter()
            .filter(|r| struck.iter().any(|d| r.contains(d.as_str())))
            .collect();
        let woke = m
            .state
            .gave_up
            .iter()
            .filter(|w| text(&w["reason"]).starts_with("obliged:strike_stalled:61"))
            .count();
        let _ = before;
        assert!(
            onto == vec![11305]
                && fights.len() == 1
                && fights[0].starts_with("fights at 9294 on the way to 11305")
                && fights[0].contains("8 engaged, 4 in reserve")
                && again_by_day[0] == 0
                && again_by_day.iter().sum::<usize>() == 1
                && stalled.len() == 1
                && woke == 1,
            "onto {onto:?}; fights {fights:?}; again by day {again_by_day:?}; stalled {stalled:?}; \
             woke {woke}\n{}",
            m.acts_said()
        );
    }

    /// F58 (a, c) (coordinator 9, 06:53; L3 run e2: the containment divisions were recalled by
    /// standing orders 66, 58, 40; four findings said the move goes again and none was sent):
    /// on L3 the strike's divisions are walked back by Armee West Nord's standing area defence
    /// 40 (the screen sent onto 6298 too): the first recall sends the move again, once, for
    /// real (the strike's one re-send is the effect check's of day 1); recalled after it, a
    /// finding wakes the player with the holding rule (own_soil_holding); then nothing more is
    /// sent.
    #[test]
    fn f58_a_recall_sends_the_move_again_once_then_wakes_with_the_holding_rule() {
        let (mut m, _, _) = ticks_filled(W18B, &w23l3_west_gives_held, 0, LIVE_L0D_EVERY);
        let struck: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["state_id"] == json!(61))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        let mut again_by_day = Vec::new();
        for _ in 1..=6 {
            set_rows(&mut m, &|d: &mut Value| {
                if struck.contains(&text(&d["id"]).to_string()) {
                    d["province_id"] = json!(11331);
                    d["state_id"] = json!(58);
                    d["moving_to"] = Value::Null;
                    d["in_combat"] = json!(false);
                    d["plan_order"] = json!(40);
                }
            });
            let at = m.tools.acts.borrow().len();
            m.now += DAY;
            m.ticks(0, LIVE_L0D_EVERY);
            again_by_day.push(
                m.tools.acts.borrow()[at..]
                    .iter()
                    .filter(|(t, a)| {
                        t == "hoi4_army_move"
                            && a["province_id"] == json!(11305)
                            && strings(a, "divisions").iter().any(|d| struck.contains(d))
                    })
                    .count(),
            );
        }
        let rows = m.outcomes();
        let said = |o: &str| -> Vec<String> {
            rows.iter()
                .filter(|r| r["closed"] == json!(o) && r["army"] == json!("Armee West Nord"))
                .map(|r| text(&r["effect"]).to_string())
                .collect()
        };
        let first = said("recalled_by_standing_order");
        let later = said("recalled_again");
        let woke: Vec<&Value> = m
            .state
            .gave_up
            .iter()
            .filter(|w| w["rule"] == json!("own_soil_holding"))
            .collect();
        // the strike's one re-send is the effect check's (day 1); since D17 the screens come
        // from armies without an area defence first (their recall re-sends: the F61 gate)
        let _ = &first;
        assert!(
            again_by_day.iter().sum::<usize>() == 1
                && later
                    .iter()
                    .any(|l| struck.iter().all(|d| l.contains(d.as_str())))
                && !woke.is_empty()
                && woke
                    .iter()
                    .all(|w| text(&w["message"]).contains("holding:")),
            "again by day {again_by_day:?}; first {first:?}; later {later:?}; woke {woke:?}"
        );
    }

    /// F58 (b) (coordinator 9, 06:53 and 07:00; bridge f14c459d: hoi4_army_front {army,
    /// state_id, divisions}): on L3 with the hold route "front" (default "move" since F62) each
    /// army's screens get, in the first tick, a front on lost 61 for exactly those divisions,
    /// which the guard lets through while it still refuses an army-wide front of a striking
    /// army; what the answer's `taken` took off which order is recorded, so they go back on it
    /// when the chain ends. With `obliged.hold_route` "move" no front is sent.
    #[test]
    fn f58_containment_screens_get_a_front_for_exactly_their_divisions() {
        let run = |route: Option<&'static str>, taken: Option<Value>| {
            ticks_filled(
                W18B,
                &move |m: &mut Moment| {
                    w23l3_bed(m);
                    // (F87: an army under a front or an area defence screens by detach into the
                    // temporary army; the front route is for an army with no standing order:
                    // Armee Pommern and Armee Sued without theirs here)
                    for (t, _, body) in m.tools.reads.iter_mut() {
                        if t != "hoi4_armies" {
                            continue;
                        }
                        for a in body["armies"].as_array_mut().into_iter().flatten() {
                            if a["army"] == json!("Armee Pommern")
                                || a["army"] == json!("Armee Süd")
                            {
                                a["plan"] = json!([]);
                            }
                        }
                    }
                    // (containment only: the strike's own route is the move's hold)
                    if let Some(r) = route {
                        m.plan["obliged"]["hold_route"] = json!({"containment": r});
                    }
                    if let Some(t) = &taken {
                        m.tools.answers.borrow_mut().insert(
                            "hoi4_army_front".into(),
                            vec![json!({"receipt": {"status": "Verified",
                                "detail": {"taken": t}}})],
                        );
                    }
                },
                0,
                LIVE_L0D_EVERY,
            )
            .0
        };
        let m = run(Some("front"), None);
        let fronts = m.tools.sent("hoi4_army_front");
        let moves = m.tools.sent("hoi4_army_move");
        // (a temporary army's screens, D17 / REVIEW M2, are moved held: not a containment front)
        let screened: HashMap<String, Vec<String>> = moves
            .iter()
            .filter(|a| {
                a["state_id"] != json!(61)
                    && !m
                        .state
                        .oblige
                        .temp_armies
                        .values()
                        .any(|t| a["army"] == json!(t.name))
            })
            .fold(HashMap::new(), |mut acc, a| {
                let ids = strings(a, "divisions");
                if ids
                    .iter()
                    .all(|d| m.state.oblige.screens.contains_key(d.as_str()))
                {
                    acc.entry(text(&a["army"]).to_string())
                        .or_default()
                        .extend(ids);
                }
                acc
            });
        let exact = !screened.is_empty()
            && screened.iter().all(|(a, ids)| {
                fronts.iter().any(|f| {
                    f["army"] == json!(a)
                        && f["state_id"] == json!(61)
                        && strings(f, "divisions") == *ids
                })
            })
            // (a temporary army's front, D17, is drawn for the army: not a containment front)
            && fronts
                .iter()
                .filter(|f| {
                    !m.state
                        .oblige
                        .temp_armies
                        .values()
                        .any(|t| f["army"] == json!(t.name))
                })
                .all(|f| f["divisions"].is_array());
        let first: Vec<String> = screened.values().next().cloned().unwrap_or_default();
        let army = screened.keys().next().cloned().unwrap_or_default();
        let mut m2 = run(
            Some("front"),
            Some(
                json!({"taken_from": [{"order": 66, "divisions": &first}], "new_order": 91,
                "holds": &first, "missing": [], "extra": [], "old_orders_standing": [66],
                "old_orders_gone": []}),
            ),
        );
        let recorded = first.iter().all(|d| {
            m2.state
                .oblige
                .unassigned
                .get(d)
                .is_some_and(|x| x.1 == 66 || x.1 > 0)
        });
        let lease = "lease".to_string();
        let (wide, why) = m2
            .state
            .act(
                &m2.tools,
                &lease,
                "hoi4_army_front",
                json!({"army": "Armee West Nord", "state_id": 61}),
                "om",
            )
            .unwrap();
        let moved = run(Some("move"), None);
        // (no containment front: the temporary army's own front, D17, is not one)
        let none = moved.tools.sent("hoi4_army_front").iter().all(|f| {
            moved
                .state
                .oblige
                .temp_armies
                .values()
                .any(|t| f["army"] == json!(t.name))
        });
        assert!(
            exact && recorded && !wide && why.starts_with("detachment_in_force") && none,
            "exact {exact} ({screened:?} vs {fronts:?}); recorded {recorded} ({army}); wide \
             {wide} {why}; move route without fronts {none}"
        );
    }

    /// F58 / busy (coordinator 9, 06:58: with real plan_order values a standing order must not
    /// read as busy): on L3 Armee West Nord's divisions on its standing area defence 40, or on
    /// an offensive drawn but not executing, still strike; on an executing offensive they do not.
    #[test]
    fn a_standing_order_or_an_unexecuted_offensive_does_not_keep_divisions_from_a_strike() {
        let run = |order: i64, executing: Option<bool>| {
            let (m, _, _) = ticks_filled(
                W18B,
                &move |m: &mut Moment| {
                    w23l3_west_gives(m);
                    set_rows(m, &|d| {
                        if d["army"] == json!("Armee West Nord") {
                            d["plan_order"] = json!(order);
                        }
                    });
                    if let Some(x) = executing {
                        for (t, _, body) in m.tools.reads.iter_mut() {
                            if t != "hoi4_armies" {
                                continue;
                            }
                            for a in body["armies"].as_array_mut().into_iter().flatten() {
                                if a["army"] == json!("Armee West Nord") {
                                    for p in a["plan"].as_array_mut().into_iter().flatten() {
                                        p["offensives"] =
                                            json!([{"id": order, "executing": x, "divisions": 23}]);
                                    }
                                }
                            }
                        }
                    }
                },
                0,
                LIVE_L0D_EVERY,
            );
            m.tools
                .sent("hoi4_army_move")
                .iter()
                .any(|a| a["state_id"] == json!(61) && origin_army(&m, a) == "Armee West Nord")
        };
        let (standing, drawn, executing) =
            (run(40, None), run(139, Some(false)), run(139, Some(true)));
        assert!(
            standing && drawn && !executing,
            "standing {standing}, drawn {drawn}, executing {executing}"
        );
    }

    /// The L3 bed AS LIVE (coordinator 9, 07:47: tonight's misses came from beds no live binary
    /// runs): the fixture positions with 61 Polish, the plan's own staging and battle sizing,
    /// and the live window w27e's real battle-plan orders (bridge eab51ae3 reads them): each
    /// division's `plan_order` (area defences, fronts, offensives drawn but not executing) and
    /// each army's plan rows from that run's start. The own-soil gates use it by default.
    fn w23l3_bed(m: &mut Moment) {
        w23l3_reduced(m);
        m.plan["obliged"]["staging_hours"] = Value::Null;
        m.plan["obliged"]["size_by_battle"] = Value::Null;
        m.tools.as_live.set(true);
        let po = read_json(&fixture(W18B, "day/w27e_plan_orders.json"))["plan_order"].clone();
        set_rows(m, &|d| {
            if let Some(o) = po.get(text(&d["id"])) {
                d["plan_order"] = o.clone();
            }
        });
        let start = read_json(&fixture(W18B, "day/w27e_armies_start.json"));
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t != "hoi4_armies" {
                continue;
            }
            for a in body["armies"].as_array_mut().into_iter().flatten() {
                if let Some(r) = list(&start, "armies")
                    .iter()
                    .find(|r| r["army"] == a["army"])
                {
                    a["plan"] = r["plan"].clone();
                }
            }
        }
    }

    /// The as-live L3 bed with staging off, kept for the tests that measure the strike AFTER
    /// its move into the lost state (direction onto the victory point, stalls, recalls,
    /// standing orders taking divisions back): staging would put up to a day of holding on the
    /// entry province before what they measure; the first tick with staging is gated by F60
    /// and `l3_first_tick_as_live_holds_to_the_live_runs`. Orders, kinds and sizing stay live.
    fn w23l3_unstaged(m: &mut Moment) {
        w23l3_bed(m);
        m.plan["obliged"]["staging_hours"] = json!(0);
    }

    /// Put every army but `keep` on an executing offensive (its divisions busy: no strike or
    /// screen from it).
    fn busy_but(m: &mut Moment, keep: &[&str]) {
        let mut busy: Vec<String> = Vec::new();
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t != "hoi4_armies" {
                continue;
            }
            for a in body["armies"].as_array_mut().into_iter().flatten() {
                if !keep.iter().any(|k| a["army"] == json!(k)) {
                    busy.push(text(&a["army"]).to_string());
                    a["plan"] = json!([{"id": 9000, "kind": "front",
                        "offensives": [{"id": 9001, "executing": true}]}]);
                }
            }
        }
        set_rows(m, &|d| {
            if busy.iter().any(|b| d["army"] == json!(b)) {
                d["plan_order"] = json!(9001);
            }
        });
    }

    /// The unstaged as-live bed where Armee West Nord (area defence 40) is the only army that
    /// gives (the others busy on executing offensives): for the tests of what an area-defence
    /// army's strike divisions meet (its order walking them back, their direction, stalls);
    /// D17 (a) otherwise strikes from the front armies first.
    fn w23l3_west_gives(m: &mut Moment) {
        w23l3_unstaged(m);
        busy_but(m, &["Armee West Nord"]);
    }

    /// `w23l3_west_gives` where the game refuses the strike's detach into the temporary army
    /// (the run's first detach): the strike goes by Armee West Nord's own name, the route left
    /// when the detach fails, so its area defence walks it back and the recall and holder rules
    /// (D15b, F58, D17 (a)) are what answer it.
    fn w23l3_west_gives_held(m: &mut Moment) {
        w23l3_west_gives(m);
        m.tools.refuse.borrow_mut().insert(
            "hoi4_army_detach".into(),
            vec![Error::new("not_applied", "the detach was not taken")],
        );
    }

    /// F60 (coordinator 9, 07:18; live w27e on 25791fbc: "strike on 321 ... 12 needed ... can
    /// give 55, committed 2": "2 of Armee West Nord wait on their entry province" and no strike
    /// move in the first tick; 61 not retaken in ten days): on the L3 bed with w27e's real
    /// orders and staging, the first tick commits the sized force (12): every division is
    /// either already on its army's entry province or sent onto one, and no entry is "unread".
    #[test]
    fn f60_the_first_tick_commits_the_sized_strike_with_real_plan_orders() {
        let (m, _, _) = ticks_filled(W18B, &w23l3_bed, 0, LIVE_L0D_EVERY);
        let line = m.state.oblige.issued.get(&61).cloned().unwrap_or_default();
        let moved: usize = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| {
                strings(a, "divisions")
                    .first()
                    .is_some_and(|d| m.state.oblige.strikers.contains_key(d.as_str()))
            })
            .map(|a| strings(a, "divisions").len())
            .sum();
        let committed = m
            .state
            .oblige
            .strikers
            .values()
            .filter(|t| **t == 61)
            .count();
        assert!(
            committed >= 12 && moved > 0 && !line.contains("is unread"),
            "committed {committed}, moved {moved}\n{line}\n{}",
            m.acts_said()
        );
    }

    /// F61 (coordinator 9, 07:18; w27e: hold unassigns, but Armee West Nord's area defence 40
    /// takes the divisions back within hours): on L3 the screen sent onto 6298 is walked back
    /// each day; it is sent back onto 6298 each time it has left (a held contact is worth the
    /// repeated order), the finding and its wake once; nothing for it after 61 is ours again.
    #[test]
    fn f61_a_screen_walked_back_is_sent_back_each_time_with_one_finding() {
        // (F87: a screen of an army whose order retakes goes as the temporary army; the walk
        // back is met when the game refuses that detach and the screen goes by its own army)
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w23l3_bed(m);
                m.tools.refuse.borrow_mut().insert(
                    "hoi4_army_detach".into(),
                    (0..40)
                        .map(|_| Error::new("not_applied", "the detach was not taken"))
                        .collect(),
                );
            },
            0,
            LIVE_L0D_EVERY,
        );
        let screen: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["province_id"] == json!(6298))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        let mut back_by_day = Vec::new();
        for _ in 1..=6 {
            set_rows(&mut m, &|d: &mut Value| {
                if screen.contains(&text(&d["id"]).to_string()) {
                    d["province_id"] = json!(11360);
                    d["state_id"] = json!(58);
                    d["moving_to"] = Value::Null;
                    d["in_combat"] = json!(false);
                    d["plan_order"] = json!(40);
                }
            });
            let at = m.tools.acts.borrow().len();
            m.now += DAY;
            m.ticks(0, LIVE_L0D_EVERY);
            back_by_day.push(
                m.tools.acts.borrow()[at..]
                    .iter()
                    .filter(|(t, a)| {
                        t == "hoi4_army_move"
                            && a["province_id"] == json!(6298)
                            && strings(a, "divisions").iter().any(|d| screen.contains(d))
                    })
                    .count(),
            );
        }
        let woke = m
            .state
            .gave_up
            .iter()
            .filter(|w| {
                w["rule"] == json!("own_soil_holding")
                    && strings(&w["evidence"], "divisions")
                        .iter()
                        .any(|d| screen.contains(d))
            })
            .count();
        assert!(
            !screen.is_empty() && back_by_day.iter().sum::<usize>() >= 3 && woke == 1,
            "screen {screen:?}; sent back by day {back_by_day:?}; woke {woke}"
        );
    }

    /// L1 AIR (coordinator 9, 06:53; w26l1: close air support over 188 answered
    /// action_not_applied with 0 wings changed, no base in range): the mission answer's reach
    /// block is read: no wing in range and no base to rebase to is the no-base finding (with
    /// the bases read), and the same mission over the same state is not posted again within a
    /// game day (here a second ask of the strike's air step).
    #[test]
    fn l1_an_air_mission_no_base_reaches_is_a_finding_and_not_posted_again() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                m.plan["obliged"]["staging_hours"] = Value::Null;
                m.plan["obliged"]["size_by_battle"] = Value::Null;
                day(m, W18B, "w20b1_d1");
                let r = read_json(&fixture(W18B, "day/w20b1_reach_763.json"));
                m.tools
                    .reads
                    .push(("hoi4_reach".into(), json!({"state_id": 763}), r));
                m.tools.reads.push((
                    "hoi4_air".into(),
                    json!({}),
                    json!({"wings": [
                        {"wing": "Jagd 1", "aircraft_type": "fighter_equipment_1", "aircraft": 80}]}),
                ));
                let reach = json!({"region_id": 37, "in_range": [], "out_of_range": ["Jagd 1"],
                    "range_unknown": [], "rebase_to": [], "rebase_none": "no_base_in_range",
                    "bases_read": 9, "nearest_bases": [{"state_id": 5, "nearest_km": 782.0,
                        "full_cover_km": 900.0, "free": 100}]});
                m.tools.refuse.borrow_mut().insert(
                    "hoi4_air_mission".into(),
                    (0..4)
                        .map(|_| {
                            Error::new("action_not_applied", "0 wings changed")
                                .with_data(json!({"changed": 0, "reach": reach.clone()}))
                        })
                        .collect(),
                );
            },
            0,
            LIVE_L0D_EVERY,
        );
        // the strike's air step asked once; a later ask over the same state (a sequel's)
        for s in m.state.oblige.staged.values_mut() {
            s.air = false;
        }
        for _ in 0..2 {
            m.now += LIVE_L0D_EVERY;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        let asks = m
            .tools
            .sent("hoi4_air_mission")
            .iter()
            .filter(|a| a["mission"] == json!("air_superiority"))
            .count();
        let found: Vec<String> = m
            .outcomes()
            .iter()
            .map(|r| text(&r["effect"]).to_string())
            .filter(|e| e.contains("air_superiority over 763: no base in range"))
            .collect();
        assert!(
            asks == 1 && !found.is_empty() && found[0].contains("no_base_in_range"),
            "asks {asks}; {found:?}\n{}",
            m.acts_said()
        );
    }

    /// D17 (coordinator 9, 07:33; bridge 5a49492b: an area defence takes back every division of
    /// its army once a game day; L3 lost 62 in 4 of 5 runs): on the L3 bed with w27e's real
    /// orders the screens come from Armee Pommern and Armee Sued (front orders 66 and 58: the
    /// hold move lasts there; checked first). With those two under area defences instead, the
    /// first tick detaches their screens into one temporary army (the first detach names it,
    /// the next joins it), which gets one narrow front on 61 along the screened states, and no
    /// move goes for them. Three days later nothing is detached or fronted again and the
    /// temporary army holds the same divisions; when 61 is ours again each home army's share
    /// goes back by a detach into it (bridge baaf997d) and the temporary army ends.
    #[test]
    fn d17_containment_from_an_area_defence_army_is_detached_and_fronted_then_returned() {
        // (a) with the real orders the screens come from the front-order armies, by move
        let (plain, _, _) = ticks_filled(W18B, &w23l3_bed, 0, LIVE_L0D_EVERY);
        let screened_by: HashSet<String> = plain
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| {
                strings(a, "divisions")
                    .iter()
                    .all(|d| plain.state.oblige.screens.contains_key(d.as_str()))
            })
            .map(|a| text(&a["army"]).to_string())
            .collect();
        // (D17 (a): the strike takes from the front armies first, so screens may also come
        // from an area-defence army: those go by detach, never by move)
        let area = area_armies(&plain);
        // (F87, live zso1/zso3: a front order walks its divisions back as an area defence does:
        // `area_armies` names both, and no screen of theirs goes by move)
        let front_first = screened_by.iter().all(|a| !area.contains(a))
            && plain
                .tools
                .sent("hoi4_army_detach")
                .iter()
                .all(|d| area.contains(text(&d["army"])));
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w23l3_bed(m);
                for (t, _, body) in m.tools.reads.iter_mut() {
                    if t != "hoi4_armies" {
                        continue;
                    }
                    for a in body["armies"].as_array_mut().into_iter().flatten() {
                        if a["army"] == json!("Armee Pommern") || a["army"] == json!("Armee Süd") {
                            for p in a["plan"].as_array_mut().into_iter().flatten() {
                                p["kind"] = json!("area_defense");
                                p["offensives"] = json!([]);
                            }
                        }
                    }
                }
                m.tools.answers.borrow_mut().insert(
                    "hoi4_army_detach".into(),
                    vec![json!({"receipt": {"status": "Verified",
                        "detail": {"joined": "Armee 9", "source_left": 22,
                            "source_gone": false}}})],
                );
            },
            0,
            LIVE_L0D_EVERY,
        );
        let detaches = m.tools.sent("hoi4_army_detach");
        let fronts: Vec<Value> = m
            .tools
            .sent("hoi4_army_front")
            .into_iter()
            .filter(|a| a["army"] == json!("Armee 9"))
            .collect();
        let temp = m
            .state
            .oblige
            .temp_armies
            .get(&61)
            .cloned()
            .unwrap_or_default();
        let held: Vec<String> = temp.home.values().flatten().cloned().collect();
        // (REVIEW M2: a held division moves only as the temporary army's, held on its screened
        // state, never by its home army or onto 61)
        let moved_area = m.tools.sent("hoi4_army_move").iter().any(|a| {
            strings(a, "divisions").iter().any(|d| held.contains(d))
                && (a["army"] != json!(temp.name)
                    || a["state_id"] == json!(61)
                    || a["hold"] != json!(true))
        });
        let first = detaches.len() >= 2
            && detaches[0]["into"].is_null()
            && detaches[1..].iter().all(|d| d["into"] == json!("Armee 9"))
            && temp.name == "Armee 9"
            && temp.home.len() >= 2
            // (the temporary army holds the strike from the first tick: no army-wide front
            // while it runs, detachment_in_force; its screens hold by their own moves, M2)
            && fronts.is_empty()
            && !moved_area;
        let n_detach = detaches.len();
        for _ in 0..3 {
            m.now += DAY;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        let later =
            m.tools.sent("hoi4_army_detach").len() == n_detach
                && m.tools
                    .sent("hoi4_army_front")
                    .iter()
                    .filter(|a| a["army"] == json!("Armee 9"))
                    .count()
                    == 0
                && m.state.oblige.temp_armies.get(&61).is_some_and(|t| {
                    t.home.values().flatten().cloned().collect::<Vec<_>>() == held
                });
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"] != json!(61));
                }
            }
        }
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let back: Vec<Value> = m.tools.sent("hoi4_army_detach")[n_detach..].to_vec();
        let homes: HashSet<String> = back.iter().map(|b| text(&b["into"]).to_string()).collect();
        let shares: Vec<String> = back.iter().flat_map(|b| strings(b, "divisions")).collect();
        let returned = back.iter().all(|b| b["army"] == json!("Armee 9"))
            && homes.len() == temp.home.len()
            && homes.iter().all(|h| temp.home.contains_key(h))
            && shares.len() == held.len()
            && m.tools.sent("hoi4_army_merge").is_empty()
            && !m.state.oblige.temp_armies.contains_key(&61);
        assert!(
            front_first && first && later && returned,
            "front-order armies first {front_first} ({screened_by:?}); first {first} (detach {detaches:?}, fronts {fronts:?}, temp {temp:?}, moved \
             from the area defence army {moved_area}); later {later}; returned {returned} \
             ({back:?})\n{}",
            m.acts_said()
        );
    }

    /// THE GATE AGAINST TONIGHT'S MISS (coordinator 9, 07:47): the first tick of the as-live L3
    /// bed against the live first ticks of w26e1 (the full pass) and w28r1..3 (the same save
    /// and start): the strike commits what they committed (12, read from their rows); each own
    /// state they screened (59, 62, 64) is screened, with at least the fewest screens any of
    /// them sent there (the full pass's count; -zi's extra Panzergruppe Nord pair is no floor),
    /// from armies whose order does not retake or by the temporary army's detach; and the directions are the armies'
    /// own (no staging on 9388, which Armee West Nord reached only through 61: F50).
    #[test]
    fn l3_first_tick_as_live_holds_to_the_live_runs() {
        let live = read_json(&fixture(W18B, "day/live_l3_first_ticks.json"));
        let (m, _, _) = ticks_filled(W18B, &w23l3_bed, 0, LIVE_L0D_EVERY);
        let ours_committed = m
            .state
            .oblige
            .strikers
            .values()
            .filter(|t| **t == 61)
            .count();
        // the armies under an area defence, from the bed's own army rows
        let area: HashSet<String> = m
            .tools
            .reads
            .iter()
            .rev()
            .find(|(t, _, _)| t == "hoi4_armies")
            .map(|(_, _, b)| {
                list(b, "armies")
                    .iter()
                    .filter(|a| {
                        list(a, "plan")
                            .iter()
                            .any(|o| o["kind"] == json!("area_defense"))
                    })
                    .map(|a| text(&a["army"]).to_string())
                    .collect()
            })
            .unwrap_or_default();
        let mut ours_screens: HashMap<i64, usize> = HashMap::new();
        let mut bad_source = Vec::new();
        for a in m.tools.sent("hoi4_army_move") {
            let ids = strings(&a, "divisions");
            if ids.is_empty()
                || !ids
                    .iter()
                    .all(|d| m.state.oblige.screens.contains_key(d.as_str()))
            {
                continue;
            }
            *ours_screens
                .entry(a["state_id"].as_i64().unwrap_or(0))
                .or_default() += ids.len();
            if area.contains(text(&a["army"])) {
                bad_source.push(a.clone());
            }
        }
        // (a temporary army's screens stand by its front: counted per state they were for)
        let detached: usize = m
            .state
            .oblige
            .temp_armies
            .values()
            .map(|t| t.home.values().map(Vec::len).sum::<usize>())
            .sum();
        // each committed striker is sent (none waits on an unread entry: -zi's miss)
        let moved_strikers: usize = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .map(|a| {
                strings(a, "divisions")
                    .iter()
                    .filter(|d| m.state.oblige.strikers.contains_key(d.as_str()))
                    .count()
            })
            .sum();
        let ours_line = m.state.oblige.issued.get(&61).cloned().unwrap_or_default();
        let via_9388 = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .any(|a| a["army"] == json!("Armee West Nord") && a["province_id"] == json!(9388));
        let mut short = Vec::new();
        let runs = live["runs"].as_object().cloned().unwrap_or_default();
        let mut floor: HashMap<i64, usize> = HashMap::new();
        for (run, r) in &runs {
            let line = text(&r["strike"]);
            let committed: usize = line
                .split("committed ")
                .nth(1)
                .and_then(|x| x.split(')').next())
                .and_then(|x| x.trim().parse().ok())
                .unwrap_or(0);
            if ours_committed < committed {
                short.push(format!(
                    "{run}: committed {ours_committed} < live {committed}"
                ));
            }
            let mut theirs: HashMap<i64, usize> = HashMap::new();
            for mv in list(r, "moves") {
                let st = mv["state_id"].as_i64().unwrap_or(0);
                let n = strings(mv, "divisions").len();
                if [59, 62, 64].contains(&st) && n <= 2 && mv["province_id"] != json!(374) {
                    *theirs.entry(st).or_default() += n;
                }
            }
            for st in [59, 62, 64] {
                let n = theirs.get(&st).copied().unwrap_or(0);
                let f = floor.entry(st).or_insert(n);
                *f = (*f).min(n);
            }
        }
        for (st, n) in floor {
            let have = ours_screens.get(&st).copied().unwrap_or(0)
                + if m.state.oblige.screened_into.get(&st) == Some(&61) {
                    detached
                } else {
                    0
                };
            if have < n.max(1) {
                short.push(format!("state {st} screened {have} < live {n}"));
            }
        }
        assert!(
            runs.len() == 4
                && short.is_empty()
                && bad_source.is_empty()
                && !via_9388
                && moved_strikers > 0
                && !ours_line.contains("is unread"),
            "{short:?}; strikers moved {moved_strikers}; screens from area-defence armies by move {bad_source:?}; West Nord via \
             9388 {via_9388}; ours {ours_screens:?}\n{}",
            m.acts_said()
        );
    }

    /// F74 (b) (live zso1, coordinator 9, 10 Dec 13:44; bins/v1201-c9int-zt, L3 own soil, 20
    /// days): the strike committed 12 (later 16), staged each army on its OWN entries (Armee
    /// Sued onto 3258/3340, Army 1 onto 9320/11331, F50), but the staging counted only the
    /// provinces touching the victory point ([9388]): every row from H+0 to H+463 said "staging
    /// 0 of 12 on [9388]", the window was extended while divisions "approached" (H+80 -> H+649)
    /// and the attack order was never sent. On the as-live L3 bed with the responsive game: the
    /// staged divisions are counted where they were sent, and within the attack window
    /// (`obliged.attack_window_days`) after the strike the attack order goes onto 61, or the
    /// staging ends with a wake that says why (D18: the unmet goal escalates, never waits); and
    /// (F87) no strike division is walked back by its own army's standing order.
    #[test]
    fn f74_b_a_staging_counts_its_divisions_where_they_were_sent_and_never_waits_past_its_window() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w23l3_bed(m);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        let staged: Vec<String> = m
            .state
            .oblige
            .staged
            .get(&61)
            .map(|s| s.divisions.iter().map(|(_, d)| d.clone()).collect())
            .unwrap_or_default();
        let mark = m.tools.acts.borrow().len();
        let window = plan_oblige::attack_window(&m.plan);
        for _ in 0..(window / DAY + 1) {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
        }
        let attack = m.tools.acts.borrow()[mark..]
            .iter()
            .filter(|(n, a)| {
                n == "hoi4_army_move"
                    && a["state_id"] == json!(61)
                    && strings(a, "divisions").iter().any(|d| staged.contains(d))
            })
            .count();
        let woke = m
            .state
            .gave_up
            .iter()
            .chain(m.game().delivered.iter())
            .any(|w| text(&w["rule"]) == "own_soil_staging");
        let rows: Vec<String> = m
            .outcomes()
            .iter()
            .map(|r| text(&r["effect"]).to_string())
            .filter(|r| r.contains(" on [") && r.contains(" of "))
            .collect();
        // F87 (coordinator 9, 17:00; zso1 H+176/H+195, zso3 ten recalls): the home army's own
        // standing order walked the staged divisions back; none of ours fights another
        let recalled: Vec<String> = m
            .outcomes()
            .iter()
            .filter(|r| {
                text(&r["closed"]).starts_with("recalled")
                    || text(&r["effect"]).contains("by standing order")
            })
            .map(|r| text(&r["effect"]).chars().take(160).collect())
            .collect();
        assert!(
            !staged.is_empty() && (attack > 0 || woke) && recalled.is_empty(),
            "staged {staged:?}; attack orders onto 61 after the strike {attack}; staging wake \
             {woke}; recalled by our own standing orders {recalled:?}; staging rows {rows:?}\n{}",
            m.acts_said()
        );
    }

    /// The temporary armies of still-lost states on the game, day by day (`days` game days
    /// after the first tick): (day, army, state, divisions) of each that the game shows with no
    /// order into its state: no front, no area defence over it, and none of its divisions in it,
    /// fighting, or marching onto it or onto the province the chain sent them to strike or stage
    /// (a screen's hold move onto its own state is no order into the lost state).
    fn temp_armies_without_order_into(
        m: &mut Moment,
        days: i64,
    ) -> (Vec<(i64, String, i64, usize)>, usize) {
        let mut missing = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for day in 1..=days {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            let temps = m.state.oblige.temp_armies.clone();
            let sent: HashMap<String, i64> = m
                .state
                .oblige
                .sent_to
                .iter()
                // (a strike's province; a screen's hold on its own state is no order into it)
                .filter(|(d, _)| m.state.oblige.strikers.contains_key(d.as_str()))
                .map(|(d, t)| (d.clone(), t.province))
                .chain(m.state.oblige.staged.values().flat_map(|s| s.posts.clone()))
                .collect();
            let g = m.game();
            for (target, t) in temps {
                if g.ours(target) {
                    continue;
                }
                let Some(a) = g.armies.get(&t.name) else {
                    continue;
                };
                seen.insert(t.name.clone());
                let by_plan = a.plan.iter().any(|o| {
                    o["kind"] == json!("front")
                        || (o["kind"] == json!("area_defense")
                            && list(o, "states").iter().any(|s| s.as_i64() == Some(target)))
                });
                let inside = g.states[&target].provinces.clone();
                let mine: Vec<(&String, &super::plan_replay_game::Div)> = g
                    .divisions
                    .iter()
                    .filter(|(_, d)| d.army == t.name)
                    .collect();
                let by_division = mine.iter().any(|(id, d)| {
                    g.state_of(d.province) == target
                        || d.in_combat
                        || d.moving_to.is_some_and(|p| {
                            inside.contains(&p) || sent.get(id.as_str()) == Some(&p)
                        })
                });
                if !by_plan && !by_division {
                    missing.push((day, t.name.clone(), target, mine.len()));
                }
            }
        }
        (missing, seen.len())
    }

    /// F89 (HIGH; coordinator 9, 17:44; live zso2 on -zu, L3 own soil: seven Verified detaches
    /// into Army 1 and Army 2, their front lists empty, and no daily read put them in 61: they
    /// stood in 58, 63 and 66; F89 in FAULTS.md, zso2/zr.txt a_temporary_army_arrives_in_lost_state
    /// "no"): on the as-live L3 bed with the responsive game, every temporary army of a state
    /// still lost has, on every daily read for six days, an order into that state (a front, an
    /// area defence over it, or a division of it in it, fighting or marching onto it or onto its
    /// strike or staging post).
    /// The as-live L3 bed run three game days with the plan's continuous planning `on` and the
    /// stage writer's heartbeat `writer` (fresh) or none: (revise outcomes, stage requests, the
    /// wakes delivered naming re-planning's readiness, the wakes delivered saying "planning is off").
    fn replan_bed(on: bool, writer: bool) -> (Vec<String>, usize, usize, usize) {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w23l3_bed(m);
                if on {
                    m.plan["continuous"] = json!({"enabled": true});
                }
                let path = m.run_dir.join("plan.json");
                std::fs::write(&path, m.plan.to_string()).unwrap();
                if writer {
                    let dir = m.run_dir.join("stage");
                    std::fs::create_dir_all(&dir).unwrap();
                    std::fs::write(dir.join(super::super::plan_stage::WRITER_FILE), "{}").unwrap();
                }
                m.state.stage.path = Some(path);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        for _ in 0..3 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
        }
        let revise: Vec<String> = m
            .outcomes()
            .into_iter()
            .filter(|o| o["outcome"] == json!("obliged:revise"))
            .map(|o| text(&o["reason"]).to_string())
            .collect();
        let requests = std::fs::read_dir(m.run_dir.join("stage"))
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .filter(|e| e.file_name().to_string_lossy().starts_with("request-"))
                    .count()
            })
            .unwrap_or(0);
        let g = m.game();
        let unready = g
            .delivered
            .iter()
            .filter(|w| w["reason"] == json!("replanning_unready"))
            .count();
        let off = g
            .delivered
            .iter()
            .filter(|w| text(&w["message"]).contains("continuous planning is off: decide"))
            .count();
        (revise, requests, unready, off)
    }

    /// RE-PLANNING THAT FIRES (coordinator 9, 10 Dec; live zwo1-3 on -zw: 116 duties went to
    /// `obliged:revise` and every one said "player woken (planning off)", and nothing named the
    /// cause once): on the as-live L3 bed, a campaign with continuous planning on and the stage
    /// writer alive writes a stage request and is never called unready; with planning off, or on
    /// with no writer, the run says so ONCE by name (one wake), no revise duty wakes the player
    /// on its own, and every revise duty's outcome names the cause.
    #[test]
    fn replan_a_campaign_re_plans_or_says_once_why_it_cannot() {
        let (revise, requests, unready, off) = replan_bed(true, true);
        assert!(
            requests >= 1 && unready == 0 && off == 0 && !revise.is_empty(),
            "ready: requests {requests}; unready wakes {unready}; planning-off wakes {off}; {revise:?}"
        );
        for (on, case) in [(false, "planning off"), (true, "no stage writer")] {
            let (revise, _, unready, off) = replan_bed(on, false);
            assert!(
                unready == 1
                    && off == 0
                    && !revise.is_empty()
                    && revise.iter().all(|r| r.starts_with("re-planning not ready")),
                "{case}: unready wakes {unready}; planning-off wakes {off}; revise outcomes {revise:?}"
            );
        }
    }

    #[test]
    fn f89_a_temporary_army_of_a_lost_state_always_has_an_order_into_it() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w23l3_bed(m);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        let (missing, armies) = temp_armies_without_order_into(&mut m, 6);
        assert!(
            armies > 0 && missing.is_empty(),
            "temporary armies seen {armies}; without an order into their lost state (day, army, \
             state, divisions) {missing:?}\n{}",
            m.acts_said()
        );
    }

    /// F89 (b) THE READ-BACK (coordinator 9, 17:44; live zso2 on -zu: the daily reads showed
    /// Army 1 and Army 2 with an empty front list and their divisions standing in 58, 63 and 66,
    /// none marching into 61, for days, and nothing was sent): on the as-live L3 bed with the
    /// responsive game, after the first tick the game and the chain are put in zso2's shape (the
    /// temporary army holds screens only, as Army 1 did from H+0 with Armee West Nord's four:
    /// its divisions halted where they stand, no plan row, no strike or staging of theirs);
    /// within the next game day an order into the lost state is sent and the game shows it on
    /// every daily read for five days.
    #[test]
    fn f89_b_a_temporary_army_read_without_an_order_into_its_state_gets_one() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w23l3_bed(m);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        let names: Vec<String> = m
            .state
            .oblige
            .temp_armies
            .values()
            .map(|t| t.name.clone())
            .collect();
        let held: Vec<(String, i64)> = m
            .state
            .oblige
            .temp_armies
            .iter()
            .flat_map(|(t, a)| a.home.values().flatten().map(move |d| (d.clone(), *t)))
            .collect();
        for (d, t) in &held {
            m.state.oblige.strikers.remove(d);
            m.state.oblige.detached.remove(d);
            m.state.oblige.screens.insert(d.clone(), *t);
        }
        m.state.oblige.staged.clear();
        for t in m.state.oblige.temp_armies.values_mut() {
            t.fronted = false;
        }
        {
            let mut g = m.game();
            for d in g.divisions.values_mut() {
                if names.contains(&d.army) {
                    d.moving_to = None;
                }
            }
            for n in &names {
                if let Some(a) = g.armies.get_mut(n) {
                    a.plan.clear();
                    a.area = None;
                }
            }
        }
        let (missing, armies) = temp_armies_without_order_into(&mut m, 5);
        assert!(
            !names.is_empty() && armies > 0 && missing.is_empty(),
            "temporary armies {names:?} (seen {armies}); without an order into their lost state \
             (day, army, state, divisions) {missing:?}; rows {:?}\n{}",
            m.outcomes()
                .iter()
                .filter(|r| text(&r["id"]).starts_with("effect:temp_army"))
                .map(|r| text(&r["effect"]).to_string())
                .collect::<Vec<_>>(),
            m.acts_said()
        );
    }

    /// (c) A RETAKEN STATE IS HELD (coordinator 9, 17:44; live zso2 on -zu: 61 retaken on day
    /// 13.6, its temporary army Army 1 returned its six divisions home at once (H+306), 68 was
    /// lost on day 15 and 61 lost AGAIN on day 18.8, empty; RESULTS.md zso2, c_state_retaken
    /// occupied per day): on the as-live L3 bed with the responsive game where an own state left
    /// empty beside the enemy falls (`undefended_falls`, the zso2 record), once 61 is ours again
    /// and 62 is lost beside it (as on zso2's day 3, 30 enemy: it stays lost), 61 is not lost
    /// again in the eight days that follow, and its temporary army still holds it.
    #[test]
    fn c_a_retaken_state_is_held_while_the_enemy_stands_beside_it() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w23l3_bed(m);
                m.game_on();
                m.game().undefended_falls = true;
                m.game().flip_hours = 24;
                m.game().flip_ratio = 1.0;
            },
            0,
            LIVE_L0D_EVERY,
        );
        let mut retaken = None;
        for _ in 0..20 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            if m.game().ours(61) {
                retaken = Some(m.now);
                break;
            }
        }
        let Some(at) = retaken else {
            panic!(
                "61 was not retaken in 20 days on the bed\n{}",
                m.acts_said()
            );
        };
        {
            let mut g = m.game();
            let t = at + 1;
            g.flip_at(t, 62, "POL", 30.0);
        }
        for _ in 0..8 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
        }
        let flips: Vec<(GameHour, i64, String)> = m
            .game()
            .flips
            .iter()
            .filter(|f| f.0 > at && (f.1 == 61 || f.1 == 62))
            .cloned()
            .collect();
        let lost_again = flips.iter().any(|f| f.1 == 61 && f.2 != "GER");
        // (62 may be struck back; while it is lost, 61's temporary army does not go home)
        let back62 = flips
            .iter()
            .find(|f| f.1 == 62 && f.2 == "GER")
            .map_or(GameHour::MAX, |f| f.0);
        let gone_early: Vec<GameHour> = m
            .outcomes()
            .iter()
            .filter(|r| {
                r["closed"] == json!("temp_army_returned")
                    || r["outcome"] == json!("temp_army_returned")
            })
            .filter(|r| text(&r["subject"]) == "strike:61")
            .filter_map(|r| r["hour"].as_i64())
            .filter(|h| *h > at && *h < back62)
            .collect();
        let held = m.state.oblige.temp_armies.get(&61).map(|t| t.name.clone());
        assert!(
            !lost_again && m.game().ours(61) && gone_early.is_empty(),
            "retaken at {at}; flips after {flips:?}; temporary army of 61 {held:?}; went home \
             while 62 was lost at {gone_early:?}\n{}",
            m.acts_said()
        );
    }

    /// The busy half of tonight's miss (coordinator 9, 08:10): the as-live L3 bed with every
    /// army that has no offensive drawn put on an EXECUTING one (its divisions busy), so the
    /// strike's size is decided by the armies whose divisions stand on offensives drawn but not
    /// executing (w27e: Süd 61, Nord 65): they give (8 past their own fronts' keep) and the
    /// first tick commits what they give, all from them. (With busy_divisions counting every offensive it commits
    /// fewer: -zi's "can give 55, committed 2" class.)
    #[test]
    fn l3_first_tick_with_the_nearest_army_busy_sizes_from_drawn_offensives() {
        let (m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w23l3_bed(m);
                let mut busy: Vec<String> = Vec::new();
                for (t, _, body) in m.tools.reads.iter_mut() {
                    if t != "hoi4_armies" {
                        continue;
                    }
                    for a in body["armies"].as_array_mut().into_iter().flatten() {
                        let drawn = list(a, "plan")
                            .iter()
                            .any(|p| !list(p, "offensives").is_empty());
                        if !drawn {
                            busy.push(text(&a["army"]).to_string());
                            a["plan"] = json!([{"id": 9000, "kind": "front",
                                "offensives": [{"id": 9001, "executing": true}]}]);
                        }
                    }
                }
                set_rows(m, &|d| {
                    if busy.iter().any(|b| d["army"] == json!(b)) {
                        d["plan_order"] = json!(9001);
                    }
                });
            },
            0,
            LIVE_L0D_EVERY,
        );
        let line = m.state.oblige.issued.get(&61).cloned().unwrap_or_default();
        let committed: Vec<&String> = m
            .state
            .oblige
            .strikers
            .iter()
            .filter(|(_, t)| **t == 61)
            .map(|(d, _)| d)
            .collect();
        let west: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| {
                let o = origin_army(&m, a);
                o != "Armee Süd" && o != "Armee Nord"
            })
            .flat_map(|a| strings(a, "divisions"))
            .filter(|d| committed.contains(&d))
            .collect();
        let give: usize = line
            .split("can give ")
            .nth(1)
            .and_then(|x| x.split(',').next())
            .and_then(|x| x.trim().parse().ok())
            .unwrap_or(0);
        assert!(
            give > 0 && committed.len() >= give.min(12) && west.is_empty(),
            "committed {}; of busy armies {west:?}\n{line}\n{}",
            committed.len(),
            m.acts_said()
        );
    }

    /// D17 (a) FOR THE STRIKE (coordinator 9, 07:47): the strike's divisions come first from
    /// armies whose standing order does not retake (a front or none): on the as-live L3 bed
    /// Armee Pommern and Armee Süd (fronts) give before Armee West Nord (area defence 40), which
    /// gives only what they leave short.
    #[test]
    fn d17_a_strike_comes_first_from_armies_that_do_not_retake() {
        let (m, _, _) = ticks_filled(W18B, &w23l3_bed, 0, LIVE_L0D_EVERY);
        let line = m.state.oblige.issued.get(&61).cloned().unwrap_or_default();
        let area = area_armies(&m);
        let mut by: HashMap<bool, usize> = HashMap::new();
        for a in m.tools.sent("hoi4_army_move") {
            let n = strings(&a, "divisions")
                .iter()
                .filter(|d| m.state.oblige.strikers.get(d.as_str()) == Some(&61))
                .count();
            *by.entry(area.contains(text(&a["army"]))).or_default() += n;
        }
        let front = by.get(&false).copied().unwrap_or(0);
        let retaking = by.get(&true).copied().unwrap_or(0);
        assert!(
            front > 0 && (retaking == 0 || front + retaking >= 12),
            "from front armies {front}, from area-defence armies {retaking}\n{line}\n{}",
            m.acts_said()
        );
    }

    /// The armies whose standing order takes their divisions back (an area defence, or a front:
    /// F87, live zso1/zso3), from the bed's last army read.
    fn area_armies(m: &Moment) -> HashSet<String> {
        m.tools
            .reads
            .iter()
            .rev()
            .find(|(t, _, _)| t == "hoi4_armies")
            .map(|(_, _, b)| {
                list(b, "armies")
                    .iter()
                    .filter(|a| {
                        list(a, "plan").iter().any(|o| {
                            o["kind"] == json!("area_defense") || o["kind"] == json!("front")
                        })
                    })
                    .map(|a| text(&a["army"]).to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// D15a (coordinator 9, 05:26; bed L3: two enemy divisions walked from 61 into empty 62,
    /// which was then lost): in the strike decision's tick each own state bordering the lost
    /// group that holds no division of ours (59 and 62) gets a screen sent onto its province
    /// bordering the enemy-held ground, from what the armies give after the strike; recorded
    /// as screens. With nothing left to give, each such state is a finding with a wake, the
    /// state with more victory points first (59, 18 points).
    #[test]
    fn d15a_an_empty_own_state_beside_the_lost_one_gets_a_screen_sent() {
        let (m, _, _) = ticks_filled(W18B, &w23l3_bed, 0, LIVE_L0D_EVERY);
        // (D17 (a): the strike stages from the front armies, some on 62's provinces: not screens)
        let screens: Vec<Value> = m
            .tools
            .sent("hoi4_army_move")
            .into_iter()
            .filter(|a| a["state_id"] == json!(59) || a["state_id"] == json!(62))
            .filter(|a| {
                !strings(a, "divisions")
                    .iter()
                    .any(|d| m.state.oblige.strikers.contains_key(d.as_str()))
            })
            .collect();
        let into: Vec<i64> = screens
            .iter()
            .filter_map(|a| a["state_id"].as_i64())
            .collect();
        let enemy: Vec<i64> = vec![268, 293, 321, 9294, 11276, 11305];
        let graph = m
            .tools
            .reads
            .iter()
            .find(|(t, _, _)| t == "hoi4_province_graph")
            .map(|r| r.2.clone())
            .unwrap_or(Value::Null);
        let borders_enemy = |p: i64| {
            list(&graph, "provinces")
                .iter()
                .find(|r| r["province"].as_i64() == Some(p))
                .is_some_and(|r| {
                    list(r, "borders")
                        .iter()
                        .any(|b| b["province"].as_i64().is_some_and(|q| enemy.contains(&q)))
                })
        };
        let recorded = screens.iter().all(|a| {
            strings(a, "divisions")
                .iter()
                .all(|d| m.state.oblige.screens.get(d) == Some(&61))
        });
        assert!(
            into.contains(&59)
                && into.contains(&62)
                && screens
                    .iter()
                    .all(|a| a["province_id"].as_i64().is_some_and(borders_enemy))
                && recorded,
            "{screens:?}\n{}\n{:?}\n{:?}",
            m.acts_said(),
            m.state.oblige.issued.get(&61),
            m.state
                .gave_up
                .iter()
                .filter(|w| text(&w["reason"]).contains("screen"))
                .collect::<Vec<_>>()
        );
        // nothing left to give: a finding and a wake per empty state, 59 (19 VP) first
        let (m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w23l3_bed(m);
                m.plan["obliged"]["holding_share"] = json!(1.0);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let woke: Vec<String> = m
            .state
            .gave_up
            .iter()
            .filter(|w| w["rule"] == json!("own_soil_screen"))
            .map(|w| text(&w["reason"]).to_string())
            .collect();
        // (64 borders 61 too and holds none of ours on this read)
        assert!(
            woke.first().map(String::as_str) == Some("obliged:screen:59")
                && woke.iter().any(|w| w == "obliged:screen:62"),
            "{woke:?}"
        );
    }

    /// D15b with the bridge's hold (13597159): every strike, sequel and screen move of named
    /// divisions carries `hold: true`; what the answer's `unassigned` took off standing order 40
    /// goes back on it with `hoi4_army_plan assign` once 61 is ours again. As live, every hold
    /// move's answer names what it took off (the server's sample re-keyed): each (army, order)
    /// goes back once, with exactly the divisions taken off it.
    #[test]
    fn d15b_held_divisions_go_back_on_their_standing_order_when_the_chain_ends() {
        let two = ["00001269:00001321", "00001269:000016c1"];
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w23l3_west_gives_held(m);
                let mut body = crate::answer_shapes::sample("hoi4_army_move.hold").unwrap();
                body["unassigned"] = json!({"orders": [{"order": 40, "divisions": two}],
                    "count": 2, "still_held": [], "reassign": "hoi4_army_plan assign"});
                m.tools
                    .answers
                    .borrow_mut()
                    .insert("hoi4_army_move".into(), vec![body]);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let moves = m.tools.sent("hoi4_army_move");
        let held = moves.iter().all(|a| a["hold"] == json!(true));
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"] != json!(61));
                }
            }
        }
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let back: Vec<Value> = m
            .tools
            .sent("hoi4_army_plan")
            .into_iter()
            .filter(|a| a["assign"].is_object())
            .collect();
        let pairs: HashSet<(String, i64)> = back
            .iter()
            .map(|a| {
                (
                    text(&a["army"]).to_string(),
                    a["assign"]["order"].as_i64().unwrap_or(0),
                )
            })
            .collect();
        let west_40 = back.iter().any(|a| {
            a["army"] == json!("Armee West Nord")
                && a["assign"]["order"] == json!(40)
                && two
                    .iter()
                    .all(|d| strings(&a["assign"], "divisions").iter().any(|x| x == d))
        });
        let taken: HashSet<String> = back
            .iter()
            .flat_map(|a| strings(&a["assign"], "divisions"))
            .collect();
        let all_held = taken.iter().all(|d| {
            two.contains(&d.as_str())
                || moves
                    .iter()
                    .any(|a| strings(a, "divisions").iter().any(|x| x == d))
        });
        assert!(
            !moves.is_empty() && held && pairs.len() == back.len() && west_40 && all_held,
            "held {held}; back {back:?}\n{}",
            m.acts_said()
        );
    }

    /// F49 (w24e1, w24e2: 62 lost to a breakout at H+120 behind an area defence over [64, 62,
    /// 59]; the reference stood 2 divisions on 62's provinces touching 61): from the first tick
    /// 62 gets named divisions ON its provinces touching 61, as many as the enemy counted on
    /// the 61 provinces they touch (hold ratio 1); no area defence is the screen.
    #[test]
    fn f49_containment_stands_on_the_provinces_touching_the_enemy_sized_by_its_count() {
        let (m, _, _) = ticks_filled(W18B, &w23l3_bed, 0, LIVE_L0D_EVERY);
        let on_62: Vec<Value> = m
            .tools
            .sent("hoi4_army_move")
            .into_iter()
            .filter(|a| a["state_id"] == json!(62))
            .collect();
        let n: usize = on_62.iter().map(|a| strings(a, "divisions").len()).sum();
        let provinces: HashSet<i64> = on_62
            .iter()
            .filter_map(|a| a["province_id"].as_i64())
            .collect();
        let area = m
            .tools
            .sent("hoi4_army_area_defense")
            .iter()
            .any(|a| ints(&a["states"]).contains(&62));
        assert!(
            n >= 2 && provinces.len() >= 2 && !area,
            "{on_62:?}\n{:?}",
            m.state.oblige.issued.get(&61)
        );
    }

    /// L1 SEQUEL (w24l1: 763 flipped at H+247 one tick after the strike's effect check had
    /// renewed itself (due again at H+258), and 188 was struck only at day 10.3 by two divisions
    /// of another army): in the tick 763 is ours the strike's own divisions go onto 188, whatever
    /// the effect check's timing.
    #[test]
    fn l1_the_sequel_strikes_on_in_the_flip_tick_whatever_the_effect_checks_timing() {
        let mut m = w19b_struck();
        let struck: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["state_id"] == json!(763))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        lose(&mut m, 188, 3.0);
        for row in m.tools.states["states"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if row["state_id"] == json!(188) {
                for p in row["provinces"].as_array_mut().into_iter().flatten() {
                    p["controller"] = json!("POL");
                }
            }
        }
        // the effect check renewed itself just now: not due when 763 flips
        m.now += LIVE_L0D_EVERY;
        for e in m.state.oblige.expects.iter_mut() {
            e.at = m.now;
        }
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"] != json!(763));
                }
            }
        }
        set_rows(&mut m, &|d| d["in_combat"] = json!(false));
        m.ticks(0, LIVE_L0D_EVERY);
        let on: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .into_iter()
            .filter(|a| a["state_id"] == json!(188))
            .flat_map(|a| strings(&a, "divisions"))
            .collect();
        assert!(
            !struck.is_empty() && struck.iter().all(|d| on.contains(d)),
            "struck {struck:?}\ninto 188 {on:?}\n{}",
            m.acts_said()
        );
    }

    /// D17 (a) THE HOLDERS (coordinator 9, 07:47; by hand on L3 the six that took 11305 walked
    /// home): Armee West Nord (area defence 40) strikes 61; its divisions take 11305 and stand
    /// there while 61 is still lost. They hold it in the lost state's temporary army: detached
    /// (at most 18 a call, no division named twice), that army fronted once on 61, their
    /// attack moves the temporary army's and none out of 61; three days later
    /// nothing more; when 61 is ours again each goes back to Armee West Nord by a detach into it.
    #[test]
    fn d17_the_divisions_holding_a_retaken_province_follow_the_containment_route() {
        let (mut m, _, _) = ticks_filled(W18B, &w23l3_west_gives_held, 0, LIVE_L0D_EVERY);
        let struck: Vec<String> = m
            .state
            .oblige
            .strikers
            .iter()
            .filter(|(_, t)| **t == 61)
            .map(|(d, _)| d.clone())
            .collect();
        set_rows(&mut m, &|d: &mut Value| {
            if struck.contains(&text(&d["id"]).to_string()) {
                d["province_id"] = json!(11305);
                d["state_id"] = json!(61);
                d["moving_to"] = Value::Null;
                d["in_combat"] = json!(false);
            }
        });
        let before = m.tools.acts.borrow().len();
        m.now += DAY;
        m.ticks(0, LIVE_L0D_EVERY);
        let later: Vec<(String, Value)> = m.tools.acts.borrow()[before..].to_vec();
        let detached: Vec<String> = later
            .iter()
            .filter(|(t, a)| t == "hoi4_army_detach" && a["army"] == json!("Armee West Nord"))
            .flat_map(|(_, a)| strings(a, "divisions"))
            .collect();
        let temp = m
            .state
            .oblige
            .temp_armies
            .get(&61)
            .cloned()
            .unwrap_or_default();
        // (its screens may have made and fronted the temporary army in the first tick: one
        // front for it over the whole run)
        let fronted = m
            .tools
            .sent("hoi4_army_front")
            .iter()
            .filter(|a| a["army"] == json!(temp.name))
            .count();
        // (the strike's attack goes on: its moves of these divisions are the temporary army's,
        // and none leaves 61)
        let moved_back = later.iter().any(|(t, a)| {
            t == "hoi4_army_move"
                && strings(a, "divisions").iter().any(|d| struck.contains(d))
                && (a["army"] != json!(temp.name) || a["state_id"] != json!(61))
        });
        let first = !struck.is_empty()
            && struck.iter().all(|d| detached.contains(d))
            && m.tools.sent("hoi4_army_detach").iter().all(|a| {
                let ids = strings(a, "divisions");
                ids.len() <= 18 && ids.iter().collect::<HashSet<_>>().len() == ids.len()
            })
            && temp
                .home
                .get("Armee West Nord")
                .is_some_and(|h| struck.iter().all(|d| h.contains(d)))
            && fronted == 1
            && !moved_back;
        let n = m.tools.acts.borrow().len();
        for _ in 0..3 {
            m.now += DAY;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        let again = m.tools.acts.borrow()[n..].iter().any(|(t, a)| {
            (t == "hoi4_army_detach" || t == "hoi4_army_front")
                && (a["army"] == json!("Armee West Nord") || a["army"] == json!(temp.name))
        });
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"] != json!(61));
                }
            }
        }
        let n = m.tools.acts.borrow().len();
        m.now += DAY;
        m.ticks(0, LIVE_L0D_EVERY);
        let home: Vec<String> = m.tools.acts.borrow()[n..]
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_detach"
                    && a["army"] == json!(temp.name)
                    && a["into"] == json!("Armee West Nord")
            })
            .flat_map(|(_, a)| strings(a, "divisions"))
            .collect();
        let returned = struck.iter().all(|d| home.contains(d))
            && !m.state.oblige.temp_armies.contains_key(&61);
        assert!(
            first && !again && returned,
            "first {first} (struck {struck:?}, detached {detached:?}, temp {temp:?}, fronted \
             {fronted}, moved back {moved_back}); again {again}; returned {returned} ({home:?})\n{}",
            m.acts_said()
        );
    }

    /// D17 (a) THE SEQUEL (coordinator 9, 07:47): on L1 Armee Nord under an area defence; when
    /// 763 is ours again its strike divisions strike on into 188 as the lost group's temporary
    /// army: detached into it, that army fronted on 188 once, and the move onto 188 is that
    /// army's.
    #[test]
    fn d17_the_sequel_of_an_area_defence_army_goes_as_a_temporary_army() {
        let mut m = w19b_struck();
        let struck: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["state_id"] == json!(763))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t != "hoi4_armies" {
                continue;
            }
            for a in body["armies"].as_array_mut().into_iter().flatten() {
                if a["army"] == json!("Armee Nord") {
                    a["plan"] = json!([{"id": 81, "kind": "area_defense"}]);
                }
            }
        }
        lose(&mut m, 188, 3.0);
        for row in m.tools.states["states"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if row["state_id"] == json!(188) {
                for p in row["provinces"].as_array_mut().into_iter().flatten() {
                    p["controller"] = json!("POL");
                }
            }
        }
        m.now += LIVE_L0D_EVERY;
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"] != json!(763));
                }
            }
        }
        set_rows(&mut m, &|d| d["in_combat"] = json!(false));
        let n = m.tools.acts.borrow().len();
        m.ticks(0, LIVE_L0D_EVERY);
        let later: Vec<(String, Value)> = m.tools.acts.borrow()[n..].to_vec();
        let temp = m
            .state
            .oblige
            .temp_armies
            .get(&188)
            .cloned()
            .unwrap_or_default();
        // (F87: Armee Nord's front already sent the 763 strike as a temporary army; a division
        // already in the temporary army holding 188 counts as detached into it)
        let detached: Vec<String> = later
            .iter()
            .filter(|(t, a)| t == "hoi4_army_detach" && a["army"] == json!("Armee Nord"))
            .flat_map(|(_, a)| strings(a, "divisions"))
            .chain(temp.home.values().flatten().cloned())
            .collect();
        let on: Vec<String> = later
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_move"
                    && a["state_id"] == json!(188)
                    && a["army"] == json!(temp.name)
            })
            .flat_map(|(_, a)| strings(a, "divisions"))
            .collect();
        let fronted = later
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_front"
                    && a["army"] == json!(temp.name)
                    && a["state_id"] == json!(188)
            })
            .count();
        assert!(
            !struck.is_empty()
                && !temp.name.is_empty()
                && struck
                    .iter()
                    .all(|d| detached.contains(d) && on.contains(d))
                && fronted == 1,
            "struck {struck:?}; detached {detached:?}; temp {temp:?}; on 188 {on:?}; fronted \
             {fronted}\n{}",
            m.acts_said()
        );
    }

    /// F51 (w24e2: "strike_joined ... owned_by_operation: Armee West Nord belongs to operation
    /// op_poland"): when the plan's operation holds the army again, a move of the strike's own
    /// divisions still goes (own soil first); an army-wide order of that army does not.
    #[test]
    fn f51_a_strikes_divisions_move_whatever_operation_owns_their_army() {
        let (mut m, _, _) = ticks_filled(W18B, &w23l3_unstaged, 0, LIVE_L0D_EVERY);
        let struck: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["state_id"] == json!(61))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        m.state
            .op_owned
            .insert("Armee West Nord".into(), "op_poland".into());
        let lease = "lease".to_string();
        let (ok, w) = m
            .state
            .act(
                &m.tools,
                &lease,
                "hoi4_army_move",
                json!({"army": "Armee West Nord", "state_id": 62, "divisions": &struck[..2],
                    "province_id": 3258}),
                "om",
            )
            .unwrap();
        let (wide, ww) = m
            .state
            .act(
                &m.tools,
                &lease,
                "hoi4_army_move",
                json!({"army": "Armee West Nord", "state_id": 62}),
                "om",
            )
            .unwrap();
        assert!(
            ok && !wide && ww.starts_with("owned_by_operation"),
            "{w}\n{ww}"
        );
    }

    /// F53 (w24l1: the strike stood at 11 to 13 % supply for ten days, no finding or wake): once
    /// a game day while the strike runs a `strike_unready` row of its own and a wake.
    #[test]
    fn f53_a_strike_at_low_supply_is_a_daily_finding_with_a_wake() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                day(m, W18B, "w21b1_d1");
                set_rows(m, &|d| {
                    if d["state_id"] == json!(5) && d["supply_percent"].is_null() {
                        d["supply_percent"] = json!(12.9);
                    }
                });
                let reach = read_json(&fixture(W18B, "day/w20b1_reach_763.json"));
                m.tools
                    .reads
                    .push(("hoi4_reach".into(), json!({"state_id": 763}), reach));
            },
            0,
            LIVE_L0D_EVERY,
        );
        for _ in 0..3 {
            m.now += DAY;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        let rows: Vec<Value> = m
            .outcomes()
            .into_iter()
            .filter(|r| {
                r["closed"] == json!("strike_unready") && r["subject"] == json!("strike:763")
            })
            .collect();
        // F59 (coordinator 9, 06:53): the first of a strike wakes, with its own key per strike
        // (an earlier wake on the state, here one admitted before, does not swallow it); later
        // rows are rows only
        let woke: Vec<Value> = m
            .state
            .gave_up
            .iter()
            .filter(|w| text(&w["reason"]).starts_with("obliged:strike_unready:763:"))
            .cloned()
            .collect();
        // w26l1's plan state: a wake on the state's old key was admitted before
        m.state
            .oblige
            .woke
            .insert("obliged:strike_unready:763".into(), (0, 0));
        let admitted = woke.first().map(|w| m.state.oblige.admit_wake(w));
        assert!(
            rows.len() >= 3
                && rows
                    .iter()
                    .all(|r| r["supply"].as_f64().is_some_and(|s| s < 0.25))
                && woke.len() == 1
                && admitted.flatten().is_some()
                && rows.iter().filter(|r| r["wake"] == json!(true)).count() <= 1,
            "{rows:?}\nwoke {woke:?}"
        );
    }

    /// D15b (coordinator 9, 05:26; bed L3: Armee West Nord's standing area defence 40 walked
    /// the hand-moved strike divisions back while `moving_to` still read the target): the strike
    /// divisions come nearer on day 1, then stand back where they started with `moving_to` the
    /// victory point and out of combat; the finding "recalled by standing order 40" names them,
    /// the order is never cleared, and the move onto 321 goes again once at most.
    #[test]
    fn d15b_a_strike_walked_back_by_its_standing_order_is_a_finding_and_one_resend() {
        let (mut m, _, _) = ticks_filled(W18B, &w23l3_west_gives_held, 0, LIVE_L0D_EVERY);
        let struck: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["state_id"] == json!(61))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        let start: HashMap<String, i64> = list(
            &read_json(&fixture(W18B, "day/w23l3_d0_supply.json")),
            "divisions",
        )
        .iter()
        .filter_map(|d| Some((text(&d["id"]).to_string(), d["province_id"].as_i64()?)))
        .collect();
        let before = m.tools.acts.borrow().len();
        for day in 1..=4 {
            let near = day == 1;
            set_rows(&mut m, &|d: &mut Value| {
                let id = text(&d["id"]).to_string();
                if struck.contains(&id) {
                    d["province_id"] = json!(if near { 11331 } else { start[&id] });
                    d["state_id"] = json!(58);
                    d["moving_to"] = json!(321);
                    d["in_combat"] = json!(false);
                    d["plan_order"] = json!(0);
                }
            });
            m.now += DAY;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        let rows: Vec<Value> = m
            .outcomes()
            .into_iter()
            .filter(|r| r["closed"] == json!("recalled_by_standing_order"))
            .filter(|r| r["army"] == json!("Armee West Nord"))
            // (F61: the screen's own recalls are its own rows)
            .filter(|r| strings(r, "divisions").iter().any(|d| struck.contains(d)))
            .collect();
        let later: Vec<(String, Value)> = m.tools.acts.borrow()[before..].to_vec();
        let again = later
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_move" && strings(a, "divisions").iter().any(|d| struck.contains(d))
            })
            .count();
        let cleared = later
            .iter()
            .any(|(t, a)| t == "hoi4_army_plan" && a["clear_orders"] == json!(true));
        assert!(
            !struck.is_empty()
                && !rows.is_empty()
                && rows.iter().all(|r| {
                    text(&r["effect"]).starts_with("recalled by standing order 40")
                        && strings(r, "divisions").iter().any(|d| struck.contains(d))
                })
                && again <= 1
                && !cleared,
            "rows {:?}; moves again {again}; cleared {cleared}\n{}",
            rows.iter()
                .map(|r| text(&r["effect"]).chars().take(200).collect::<String>())
                .collect::<Vec<_>>(),
            m.acts_said()
        );
    }

    /// CONTAINMENT (coordinator 9, 04:58; l3bed w23l3: two enemy divisions broke out of the
    /// lost state into the own state beside it that nothing guarded): with the holding share
    /// at 0 (every division could go), each own state bordering the lost one that a giving army
    /// stands in keeps `obliged.screen_per_state` (default 1) of that army's divisions, recorded
    /// so no other own-soil decision takes it (here the one on 188 did) while 763 is lost.
    #[test]
    fn containment_each_bordering_own_state_keeps_a_screen_while_the_strike_runs() {
        let (m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                // (the strike must want every division, at 2:1 on the 12 counted: battle sizing
                // would take 10 and leave the rest for any reason, screen or none)
                w18_unstaged(m);
                m.plan["obliged"]["screen_per_state"] = Value::Null;
                m.plan["obliged"]["holding_share"] = json!(0.0);
                day(m, W18B, "d1");
                // more counted than the army has: without a screen every division would go
                set_count(m, 763, 12.0);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let line = m.state.oblige.issued.get(&763).cloned().unwrap_or_default();
        let supply = m
            .tools
            .reads
            .iter()
            .rev()
            .find(|(t, a, _)| t == "hoi4_supply" && a["summary"] == json!(false))
            .map(|r| r.2.clone())
            .unwrap_or(Value::Null);
        let sent: HashSet<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        let screened: Vec<(String, i64)> = list(&supply, "divisions")
            .iter()
            .filter(|d| text(&d["army"]) == "Armee Nord" && d["state_id"] == json!(5))
            .filter(|d| !sent.contains(text(&d["id"])))
            .map(|d| (text(&d["id"]).to_string(), 5))
            .collect();
        assert!(
            line.contains("can give 23")
                && screened.len() == 1
                && m.state.oblige.screens.get(&screened[0].0) == Some(&763),
            "{line}\nleft in 5: {screened:?}\n{}",
            m.acts_said()
        );
    }

    /// F36 BRING THE SIZED FORCE INTO CONTACT (coordinator 02:22; w18b: 24 of Armee Nord in
    /// state 5, 3 in contact with 763, 10 enemy counted): the first tick orders the sized force
    /// (20 at 2:1, each army keeping its holding share) as named divisions onto 763's victory
    /// point 6332, nearest first; no front, no wake. At day 1 they read neither marching onto it
    /// nor fighting (the bed's day-1 places, no moving_to): each move is sent again once.
    #[test]
    fn f36_the_sized_force_is_brought_into_contact() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_unstaged(m);
                day(m, W18B, "d1");
            },
            0,
            LIVE_L0D_EVERY,
        );
        let strikes: Vec<Value> = m
            .tools
            .sent("hoi4_army_move")
            .into_iter()
            .filter(|a| a["state_id"] == json!(763) && a["divisions"].is_array())
            .collect();
        let n: usize = strikes.iter().map(|a| strings(a, "divisions").len()).sum();
        // (F87: Armee Nord's front would walk its strike home: it goes as the temporary army)
        let nord = strikes.iter().any(|a| origin_army(&m, a) == "Armee Nord");
        let temps: HashSet<String> = m
            .state
            .oblige
            .temp_armies
            .values()
            .map(|t| t.name.clone())
            .collect();
        let fronts = m
            .tools
            .sent("hoi4_army_front")
            .iter()
            .chain(m.tools.sent("hoi4_army_offensive").iter())
            .filter(|f| !temps.contains(text(&f["army"])))
            .count();
        let woke = m
            .state
            .gave_up
            .iter()
            .any(|w| text(&w["reason"]).starts_with("obliged:force:763"));
        // without a reach read: Armee Nord alone (in state 5 bordering 763); its front faces 13
        // counted (Danzig 1, Bialystok 4, Plock 1, Gdynia 7) and keeps 13 of its 24
        // (the whole line from the player's default wake: the issued record keeps 480
        // characters, and the temporary army's detach, F87, now comes first in it)
        let line: String = m
            .state
            .gave_up
            .iter()
            .map(|w| text(&w["message"]).to_string())
            .chain(m.state.oblige.issued.get(&763).cloned())
            .filter(|r| r.contains("own soil 763: strike"))
            .collect();
        assert!(
            n == 11
                && nord
                && line.contains("Armee Nord keeps 13 of 24")
                && strikes.iter().all(|a| a["province_id"] == json!(6332))
                && fronts == 0
                && !woke,
            "strikes {n} divisions {strikes:?}; fronts/offensives {fronts}; force wake {woke}\n{line}\n{}",
            m.acts_said()
        );
        m.now += DAY + LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let moves = m.tools.sent("hoi4_army_move");
        let again: Vec<usize> = strikes
            .iter()
            .map(|a| moves.iter().filter(|x| *x == a).count())
            .collect();
        assert!(
            again.iter().all(|c| *c == 2),
            "each strike sent {again:?} times"
        );
    }

    /// A `hoi4_reach` answer for 763 in the bridge's shape (`states[]` per state): Armee Nord
    /// (state 5) at distance 1, Armee Mitte (state 66) at 5, Armee Süd without a land route;
    /// division_ids from the moment's division list.
    fn reach_763(m: &mut Moment) {
        let ids = |m: &Moment, a: &str| -> Vec<String> {
            m.tools
                .reads
                .iter()
                .filter(|(t, q, _)| t == "hoi4_supply" && q["summary"] == json!(false))
                .flat_map(|(_, _, b)| list(b, "divisions").to_vec())
                .filter(|d| d["army"] == json!(a))
                .map(|d| text(&d["id"]).to_string())
                .collect()
        };
        let nord = ids(m, "Armee Nord");
        let mitte = ids(m, "Armee Mitte");
        let row = |a: &str, ids: &[String], d: Value| {
            json!({"army": a, "divisions": ids.len(), "division_ids": ids,
                "reachable_count": ids.len(), "distance": d, "land_route": !ids.is_empty(),
                "nearest_division": ids.first(), "unplaced": 0,
                "path": {"distance": d, "states": [], "provinces": [], "crosses": []}})
        };
        m.tools.reads.push((
            "hoi4_reach".into(),
            json!({"state_id": 763}),
            json!({"states": [{"state_id": 763, "own_border_provinces": [6402, 11245],
                "ports": [], "armies": [row("Armee Nord", &nord, json!(1)),
                    row("Armee Mitte", &mitte, json!(5)), row("Armee Süd", &[], Value::Null)]}],
                "elapsed_ms": 3.0}),
        ));
    }

    fn strikes_on_763(m: &Moment) -> Vec<(String, Vec<String>)> {
        m.tools
            .sent("hoi4_army_move")
            .into_iter()
            .filter(|a| a["state_id"] == json!(763) && a["province_id"] == json!(6332))
            .map(|a| (origin_army(m, &a), strings(&a, "divisions")))
            .collect()
    }

    /// The army a move's divisions came from: the army of the detach that first named them (a
    /// strike of an army under an area defence goes as the lost state's temporary army), else
    /// the move's own army.
    fn origin_army(m: &Moment, mv: &Value) -> String {
        let ids = strings(mv, "divisions");
        m.tools
            .acts
            .borrow()
            .iter()
            .find(|(t, a)| {
                t == "hoi4_army_detach" && strings(a, "divisions").iter().any(|d| ids.contains(d))
            })
            .map(|(_, a)| text(&a["army"]).to_string())
            .unwrap_or_else(|| text(&mv["army"]).to_string())
    }

    /// F36 SIZING WITH REACH (coordinator 9, 02:34): with hoi4_reach answering, the strike takes
    /// its force from every army that can reach, nearest first, each keeping its share, until
    /// 2:1 against the 10 counted is covered: with the plan's half share 12 from Armee Nord and
    /// 8 from Armee Mitte; with the judged share Armee Nord keeps 13 (its front faces 13) and
    /// gives 11, Armee Mitte keeps 7 (Poznan 7) and gives the other 9. No wake, no other army.
    #[test]
    fn f36_with_reach_the_strike_takes_every_army_that_can_reach_nearest_first() {
        for (half, want) in [(true, [12, 8]), (false, [11, 9])] {
            let (m, _, _) = ticks_filled(
                W18B,
                &|m: &mut Moment| {
                    w18_unstaged(m);
                    day(m, W18B, "d1");
                    reach_763(m);
                    if half {
                        m.plan["obliged"]["holding_share"] = json!(0.5);
                    }
                },
                0,
                LIVE_L0D_EVERY,
            );
            let got: Vec<(String, usize)> = strikes_on_763(&m)
                .into_iter()
                .map(|(a, d)| (a, d.len()))
                .collect();
            let woke = m.state.gave_up.iter().any(|w| {
                let r = text(&w["reason"]);
                r.starts_with("obliged:force:763") || r.starts_with("obliged:strike:763")
            });
            let line = m.state.oblige.issued.get(&763).cloned().unwrap_or_default();
            assert!(
                got == vec![
                    ("Armee Nord".to_string(), want[0]),
                    ("Armee Mitte".to_string(), want[1])
                ] && !woke
                    && m.tools.sent("hoi4_army_front").is_empty(),
                "half {half}: {got:?} woke {woke}\n{line}\n{}",
                m.acts_said()
            );
        }
    }

    /// F36 ESCALATION REPLAYED (coordinator 9, 02:34): a strike whose divisions read neither
    /// marching nor fighting is sent again once at day 1; still absent at day 2 it escalates
    /// (level 1: 40 needed against the 10 counted) and the next tick adds the next nearest
    /// divisions that can reach and were not sent: Armee Mitte's other 8 (Armee Nord has given
    /// all its front spares).
    #[test]
    fn f36_an_absent_strike_escalates_by_the_next_nearest_divisions() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_unstaged(m);
                day(m, W18B, "d1");
                reach_763(m);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let first: Vec<String> = strikes_on_763(&m).into_iter().flat_map(|x| x.1).collect();
        for _ in 0..2 {
            m.now += DAY + LIVE_L0D_EVERY;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let added: Vec<(String, Vec<String>)> = strikes_on_763(&m)
            .into_iter()
            .filter(|(_, d)| d.iter().all(|i| !first.contains(i)))
            .collect();
        // (F87: Armee Nord's strike goes as the temporary army: its effect rows carry that name)
        let striker = m
            .state
            .oblige
            .temp_armies
            .get(&763)
            .map_or_else(|| "Armee Nord".to_string(), |t| t.name.clone());
        let rows: Vec<Value> = effect_rows(&m, "Armee Nord:763")
            .into_iter()
            .chain(effect_rows(&m, &format!("{striker}:763")))
            .collect();
        assert!(
            rows.iter().any(|r| r["closed"] == json!("escalated"))
                && m.state.oblige.escalation.get(&763) == Some(&1)
                && added.len() == 1
                && added[0].0 == "Armee Mitte"
                && added[0].1.len() == 8,
            "first {} added {added:?} escalation {:?}\nrows {rows:?}\n{}",
            first.len(),
            m.state.oblige.escalation.get(&763),
            m.acts_said()
        );
    }

    /// The w18b bed at its first tick (the same save as w19b), its reads of day 1, the strike sent.
    fn w19b_struck() -> Moment {
        let (m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                day(m, W18B, "d1");
            },
            0,
            LIVE_L0D_EVERY,
        );
        m
    }

    /// The w19b check (coordinator 9, 02:53): on w19b's real hoi4_reach answer for 763 (the
    /// bridge's states[] shape: Armee Nord distance 1 with 24 of 24 reachable, every other army
    /// without a land route across Polish-held state 5) the strike takes Armee Nord alone, the
    /// 11 its front can spare (it keeps the 13 it faces), and no other army.
    #[test]
    fn f36_w19b_real_reach_answer_sizes_armee_nord_alone() {
        let (m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_unstaged(m);
                day(m, W18B, "d1");
                let reach = read_json(&fixture(W18B, "day/w19b_reach_763.json"));
                m.tools
                    .reads
                    .push(("hoi4_reach".into(), json!({"state_id": 763}), reach));
            },
            0,
            LIVE_L0D_EVERY,
        );
        let got: Vec<(String, usize)> = strikes_on_763(&m)
            .into_iter()
            .map(|(a, d)| (a, d.len()))
            .collect();
        let line = m.state.oblige.issued.get(&763).cloned().unwrap_or_default();
        assert!(
            got == vec![("Armee Nord".to_string(), 11)] && line.contains("by hoi4_reach"),
            "{got:?}\n{line}"
        );
    }

    /// D14 (coordinator 9, the twin of D12): the key paths the executor reads per answer.
    /// `[]` steps into every element of an array, `*` into every value of an object keyed by id.
    const READ_PATHS: &[(&str, &[&str])] = &[
        (
            "hoi4_reach",
            &[
                "states[].state_id",
                "states[].armies[].army",
                "states[].armies[].division_ids[]",
                "states[].armies[].distance",
                "states[].armies[].land_route",
                "states[].armies[].path.crosses[].controller",
                "states[].armies[].path.provinces[]",
                "states[].armies[].path.states[]",
                "states[].ports",
            ],
        ),
        (
            "hoi4_wars",
            &[
                "occupied_own_states[].state_id",
                "occupied_own_states[].enemy_divisions",
                "enemy_held_adjacent_states[].state_id",
                "enemy_held_adjacent_states[].enemy_divisions",
                "enemy_held_adjacent_states[].adjacent_own_states[]",
                "hostile_tags[].tag",
                "threatened_own_states[].state_id",
                "threatened_own_states[].own_divisions",
                "threatened_own_states[].defended",
                "enemy_divisions_by_province.*.*",
            ],
        ),
        (
            "hoi4_supply",
            &[
                "divisions[].id",
                "divisions[].army",
                "divisions[].state_id",
                "divisions[].province_id",
                "divisions[].moving_to",
                "divisions[].in_combat",
                "divisions[].plan_order",
            ],
        ),
        (
            "hoi4_armies",
            &[
                "armies[].army",
                "armies[].division_count",
                "armies[].divisions[]",
                "armies[].plan_executing",
                "armies[].states.*",
                "armies[].plan[].offensives[].division_ids[]",
                "armies[].plan[].offensives[].executing",
                "armies[].plan[].offensives[].progress",
                "armies[].plan[].offensives[].path_states[]",
            ],
        ),
        (
            "hoi4_states.exact",
            &[
                "states[].state_id",
                "states[].provinces[].province",
                "states[].provinces[].controller",
                "states[].provinces[].victory_points",
            ],
        ),
        (
            "hoi4_province_graph",
            &[
                "provinces[].province",
                "provinces[].state_id",
                "provinces[].borders[].province",
                "provinces[].borders[].special",
            ],
        ),
        (
            "hoi4_battles",
            &[
                "list[].state",
                "list[].province",
                "list[].hours",
                "list[].our_side",
                "list[].winning",
            ],
        ),
    ];

    /// The JSON kinds found at `path` in `v` ("null" for a present null; empty when absent).
    fn kinds_at(v: &Value, path: &str) -> std::collections::BTreeSet<&'static str> {
        let mut now: Vec<&Value> = vec![v];
        for step in path.split('.') {
            let (key, each) = match step.strip_suffix("[]") {
                Some(k) => (k, true),
                None => (step, false),
            };
            let mut next: Vec<&Value> = Vec::new();
            for x in now {
                let got: Vec<&Value> = if key == "*" {
                    x.as_object()
                        .map(|m| m.values().collect())
                        .unwrap_or_default()
                } else {
                    x.get(key).into_iter().collect()
                };
                for g in got {
                    if each {
                        next.extend(g.as_array().into_iter().flatten());
                    } else {
                        next.push(g);
                    }
                }
            }
            now = next;
        }
        now.iter()
            .map(|x| match x {
                Value::Null => "null",
                Value::Bool(_) => "bool",
                Value::Number(_) => "number",
                Value::String(_) => "string",
                Value::Array(_) => "array",
                Value::Object(_) => "object",
            })
            .collect()
    }

    /// D14 (coordinator 9, 03:42 addition): the order answers the executor reads, from the
    /// server's own samples: the move's already_ordered and not_moved, the execute's empty orders,
    /// the front's army_cannot_reach, the group refusal's armies, the air mission's reach. An
    /// error sample is read as `State::act` keeps it (`last_answer`: its code and data).
    #[test]
    fn d14_the_order_answer_samples_read_through_the_executor() {
        let s =
            |n: &str| crate::answer_shapes::sample(n).unwrap_or_else(|| panic!("no sample {n}"));
        let kept = |n: &str| {
            let e = &s(n)["error"];
            json!({"code": e["code"], "data": e["data"]})
        };
        assert_eq!(move_reply(&s("hoi4_army_move")), (false, Vec::new()));
        assert!(move_reply(&s("hoi4_army_move.already_ordered")).0);
        let (_, not_moved) = move_reply(&s("hoi4_army_move.not_moved"));
        let whys: Vec<&str> = not_moved.iter().map(|r| text(&r["why"])).collect();
        assert!(
            ["in_combat", "heading_elsewhere", "unplaced"]
                .iter()
                .all(|w| whys.contains(w))
                && not_moved.iter().all(|r| r["id"].is_string()),
            "{not_moved:?}"
        );
        let empty = ints(
            &s("hoi4_army_plan.plan_order_without_divisions")["receipt"]["detail"]
                ["plan_order_without_divisions"]["orders"],
        );
        assert_eq!(empty, [71, 72]);
        let cannot = kept("hoi4_army_front.army_cannot_reach");
        assert_eq!(cannot["code"], json!("army_cannot_reach"));
        assert!(
            cannot["data"]["nearest_reachable_border_states"].is_array(),
            "{cannot}"
        );
        let group = kept("hoi4_army_offensive.army_group_not_army");
        assert_eq!(group["code"], json!("army_group_not_army"));
        assert_eq!(
            strings(&group["data"], "armies"),
            ["Armee Nord", "3. Armee"]
        );
        let far = kept("hoi4_air_mission.region_out_of_range");
        assert_eq!(far["code"], json!("region_out_of_range"));
        let rebase = air_rebase_of(&far["data"], &HashMap::new());
        assert!(
            rebase
                .as_ref()
                .is_some_and(|(b, w)| *b > 0 && !w.is_empty()),
            "{far}"
        );
        let near = s("hoi4_air_mission");
        assert!(near["receipt"].is_object(), "{near}");
    }

    /// D14 (1): every server sample (`answer_shapes`, the server's own code on a fixed input)
    /// goes through the executor's own readers and the values come out, not defaults: a renamed
    /// or moved field fails here.
    #[test]
    fn d14_every_server_sample_reads_through_the_executors_readers() {
        let s =
            |n: &str| crate::answer_shapes::sample(n).unwrap_or_else(|| panic!("no sample {n}"));
        for n in crate::answer_shapes::NAMES {
            assert!(crate::answer_shapes::sample(n).is_some(), "{n}");
        }
        // reach: the per-state row, the armies that walk there (no route, unplaced: none)
        let row = plan_oblige::reach_row(&s("hoi4_reach"), 763);
        let reach = plan_oblige::reachable(&row, &Value::Null, &HashSet::new(), &[]);
        assert_eq!(reach.len(), 1, "{reach:?}");
        assert_eq!(
            reach["Armee Nord"],
            vec!["33:17".to_string(), "33:18".to_string()]
        );
        let crossed: Vec<String> = list(&row, "armies")
            .iter()
            .flat_map(|a| plan_oblige::crossed_tags(&a["path"]))
            .collect();
        assert_eq!(crossed, vec!["SOV".to_string()]);
        // wars: counted enemy, unread is None (never 0), hostile tags, enemy by province
        let wars = s("hoi4_wars");
        assert_eq!(plan_oblige::enemy_counted(&wars, 2), Some(2.0));
        assert_eq!(plan_oblige::enemy_counted(&s("hoi4_wars.unread"), 2), None);
        assert_eq!(
            plan_oblige::hostile_tag_list(&wars),
            vec!["POL".to_string()]
        );
        let by_p = plan_oblige::enemy_by_province(&wars);
        assert_eq!((by_p.get(&20), by_p.get(&30)), (Some(&2.0), Some(&1.0)));
        // states: the enemy's provinces of the state, its victory point first
        let st = list(&s("hoi4_states.exact"), "states")[0].clone();
        let theirs = plan_oblige::retake_provinces_of(&st, "GER", &[]);
        assert_eq!(
            theirs.as_ref().and_then(|t| t.first().copied()),
            Some(6332),
            "{theirs:?}"
        );
        // graph: the group's provinces and their land borders
        for g in ["hoi4_province_graph", "hoi4_province_graph.no_terrain"] {
            let c = plan_oblige::contact_provinces(&s(g), &[763]);
            assert!(c.contains(&6402) && c.contains(&6332), "{g}: {c:?}");
        }
        // supply: the division rows the effect check and the holding rule read
        for n in ["hoi4_supply", "hoi4_supply.supply_unavailable"] {
            let sup = s(n);
            let rows: Vec<&Value> = list(&sup, "divisions").iter().collect();
            let (moving, fighting, to) = plan_oblige::march_read(&rows, &[6332]);
            assert_eq!((moving, fighting, to), (1, 1, vec![6332]), "{n}");
            let (keep, rule) =
                plan_oblige::army_keeps(&json!({}), &wars, &sup, "Armee Nord", &[763]);
            assert!(keep <= 2 && rule.contains(" of 2"), "{n}: {rule}");
        }
        // armies: the offensive's states (path_states when its target is null) and divisions
        for n in ["hoi4_armies", "hoi4_army_state.fallback"] {
            let a = s(n);
            let offs: Vec<Value> = list(&a, "armies")
                .iter()
                .flat_map(|r| list(r, "plan").to_vec())
                .flat_map(|p| list(&p, "offensives").to_vec())
                .collect();
            assert_eq!(plan_oblige::offensive_states(&offs[0]), vec![763], "{n}");
            assert_eq!(
                strings(&offs[0], "division_ids"),
                vec!["33:17".to_string()],
                "{n}"
            );
        }
        // battles: the finding's fields
        let b = list(&s("hoi4_battles"), "list")[0].clone();
        assert!(
            b["state"].is_i64() && b["province"].is_i64() && b["hours"].is_number(),
            "{b}"
        );
    }

    /// Every read path and each of its prefixes (`a[].b.c` gives `a[]`, `a[].b`, `a[].b.c`;
    /// `a[]` also `a`): an answer of another kind at a step on the way fails too.
    fn prefixes(paths: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for p in paths {
            let steps: Vec<&str> = p.split('.').collect();
            for i in 1..=steps.len() {
                let q = steps[..i].join(".");
                if let Some(bare) = q.strip_suffix("[]") {
                    out.push(bare.to_string());
                }
                out.push(q);
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// The read paths of `tool` where `body` holds a kind the server's sample never writes.
    fn shape_mismatches(tool: &str, body: &Value, from: &str) -> Vec<String> {
        let Some((_, paths)) = READ_PATHS.iter().find(|(t, _)| *t == tool) else {
            return Vec::new();
        };
        let sample = crate::answer_shapes::sample(tool).unwrap_or(Value::Null);
        let mut out = Vec::new();
        for p in prefixes(paths) {
            let server = kinds_at(&sample, &p);
            for k in kinds_at(body, &p) {
                if k != "null" && !server.contains(k) {
                    out.push(format!(
                        "{from}: {tool} {p} is {k}, the server writes {server:?}"
                    ));
                }
            }
        }
        out
    }

    /// D14 (2): every key path the executor reads exists in the server's sample, and the replay
    /// fixtures' answers for these reads carry the same kinds at those paths (a hand-written or
    /// old answer of another shape fails here, not in a live round).
    #[test]
    fn d14_fixture_answers_have_the_servers_key_paths() {
        let mut bad: Vec<String> = Vec::new();
        for (tool, paths) in READ_PATHS {
            let sample = crate::answer_shapes::sample(tool).unwrap();
            for p in prefixes(paths) {
                if kinds_at(&sample, &p).is_empty() {
                    bad.push(format!("{tool}: the server's sample has no {p}"));
                }
            }
        }
        // the check bites: the shapes the relief read before D14 (tags as strings, enemy by
        // province flat) are not the server's
        let old = json!({"hostile_tags": ["POL"], "enemy_divisions_by_province": {"6332": 2}});
        assert_eq!(shape_mismatches("hoi4_wars", &old, "old").len(), 2);
        let check = |tool: &str, body: &Value, from: &str, bad: &mut Vec<String>| {
            bad.extend(shape_mismatches(tool, body, from));
        };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("replay");
        let mut dirs: Vec<PathBuf> = Vec::new();
        for run in std::fs::read_dir(&root).unwrap().flatten() {
            let p = run.path();
            if p.join("bodies.jsonl").exists() {
                dirs.push(p);
            } else if p.is_dir() {
                dirs.extend(std::fs::read_dir(&p).unwrap().flatten().map(|d| d.path()));
            }
        }
        let mut seen = 0;
        for d in dirs {
            let from = d.strip_prefix(&root).unwrap().display().to_string();
            for l in std::fs::read_to_string(d.join("bodies.jsonl"))
                .unwrap_or_default()
                .lines()
            {
                let Ok(r) = serde_json::from_str::<Value>(l) else {
                    continue;
                };
                let tool = text(&r["tool"]);
                let tool = if tool == "hoi4_states" {
                    "hoi4_states.exact"
                } else {
                    tool
                };
                check(tool, &r["body"], &from, &mut bad);
                seen += 1;
            }
            if let Ok(st) = std::fs::read_to_string(d.join("states.json")) {
                if let Ok(v) = serde_json::from_str::<Value>(&st) {
                    check(
                        "hoi4_states.exact",
                        &v,
                        &format!("{from}/states.json"),
                        &mut bad,
                    );
                }
            }
            for f in std::fs::read_dir(d.join("day"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let name = f.file_name().to_string_lossy().to_string();
                let tool = ["supply", "armies", "battles", "reach"]
                    .iter()
                    .find(|k| name.contains(&format!("_{k}")))
                    .map(|k| format!("hoi4_{k}"));
                if let (Some(tool), Ok(v)) = (tool, std::fs::read_to_string(f.path())) {
                    if let Ok(v) = serde_json::from_str::<Value>(&v) {
                        check(&tool, &v, &format!("{from}/day/{name}"), &mut bad);
                        seen += 1;
                    }
                }
            }
        }
        bad.sort();
        bad.dedup();
        assert!(
            seen > 0 && bad.is_empty(),
            "{} mismatches:\n{}",
            bad.len(),
            bad.join("\n")
        );
    }

    /// Coordinator 9, 03:11 (1a): the strike reads the server's answer to its move: of the
    /// divisions it names in `not_moved`, the one fighting runs the attack, the one another order
    /// holds is named with its plan order, and the one not ordered is sent again once, by name.
    #[test]
    fn a_strike_reads_not_moved_and_sends_only_the_unordered_again() {
        let (m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_unstaged(m);
                day(m, W18B, "d1");
                m.tools.answers.borrow_mut().insert(
                    "hoi4_army_move".into(),
                    vec![json!({"receipt": {"status": "Verified", "detail": {
                        "divisions": 11, "divisions_heading": 8, "divisions_there": 0,
                        "not_moved": [
                            {"id": "00001269:00001705", "province": 6402, "moving_to": null,
                                "why": "not_ordered"},
                            {"id": "00001269:000028b0", "province": 6402, "moving_to": 11245,
                                "why": "heading_elsewhere"},
                            {"id": "00001269:00002ae1", "province": 6402, "moving_to": null,
                                "why": "in_combat"}]}}})],
                );
            },
            0,
            LIVE_L0D_EVERY,
        );
        let moves: Vec<Value> = m
            .tools
            .sent("hoi4_army_move")
            .into_iter()
            .filter(|a| a["state_id"] == json!(763))
            .collect();
        // (the whole line from the player's default wake: the issued record keeps 480
        // characters, and the temporary army's detach, F87, now comes first in it)
        let line: String = m
            .state
            .gave_up
            .iter()
            .map(|w| text(&w["message"]).to_string())
            .chain(m.state.oblige.issued.get(&763).cloned())
            .filter(|r| r.contains("own soil 763: strike"))
            .collect();
        assert!(
            moves.len() == 2
                && moves[1]["divisions"] == json!(["00001269:00001705"])
                && moves[1]["province_id"] == json!(6332)
                && line.contains("taken by another order")
                && line.contains("fights"),
            "{moves:?}\n{line}"
        );
    }

    /// Coordinator 9, 03:11 (1a, open since round 16): an execute the server answers with
    /// `plan_order_without_divisions` gets each empty order deleted in the same call.
    #[test]
    fn an_empty_plan_order_named_by_the_execute_is_deleted() {
        let (m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                day(m, W18B, "d1");
                lose(m, 188, 1.0);
                m.plan["obliged"]["attack_ratio"] = json!(0.05);
                m.tools.answers.borrow_mut().insert(
                    "hoi4_army_plan".into(),
                    vec![json!({"receipt": {"status": "Verified", "detail": {
                        "executing": true, "unexecuted": [],
                        "plan_order_without_divisions": {"orders": [912]}}}})],
                );
            },
            0,
            LIVE_L0D_EVERY,
        );
        let deleted = m
            .tools
            .sent("hoi4_army_plan")
            .iter()
            .any(|a| a["delete_order"] == json!(912));
        assert!(deleted, "{}", m.acts_said());
    }

    /// GENERALISE WHAT PASSED (coordinator 9, 03:11): an invented country and map, no real tag,
    /// state or province. We are AAA; BBB and CCC are at war with us; DDD is an ally. State 4001
    /// is our lost capital (BBB), 4002 is lost with two victory points held by BBB and CCC,
    /// 4003 is lost with no victory point, 4004 is an island reachable only by sea, 4005 is ours
    /// (our armies stand there, bordering BBB's 4010 and CCC's 4011), 4006 is lost with an
    /// ally's troops holding one of its provinces.
    const INVENTED: &str = "live-invented/1936.06.01.12";

    fn invented() -> Value {
        json!({
            "wars": {
                "hostile_tags": [{"tag": "BBB", "basis": ["war_relation"]},
                    {"tag": "CCC", "basis": ["war_relation"]}],
                "occupied_own_states": [
                    {"state_id": 4001, "controller": "BBB", "enemy_divisions": 4, "own_divisions": 0},
                    {"state_id": 4002, "controller": "BBB", "enemy_divisions": 3, "own_divisions": 0},
                    {"state_id": 4003, "controller": "CCC", "enemy_divisions": 1, "own_divisions": 0},
                    {"state_id": 4004, "controller": "CCC", "enemy_divisions": 2, "own_divisions": 0},
                    {"state_id": 4006, "controller": "BBB", "enemy_divisions": 0, "own_divisions": 0}],
                "enemy_held_adjacent_states": [
                    {"state_id": 4010, "controller": "BBB", "enemy_divisions": 3, "adjacent_own_states": [4005]},
                    {"state_id": 4011, "controller": "CCC", "enemy_divisions": 2, "adjacent_own_states": [4005]}],
                "enemy_divisions_by_province": {"4002": {"50021": 2, "50022": 1}, "4004": {"50041": 2}}
            },
            "states": {
                "4002": {"state_id": 4002, "provinces": [
                    {"province": 50021, "controller": "BBB", "victory_points": 10.0},
                    {"province": 50022, "controller": "CCC", "victory_points": 5.0},
                    {"province": 50023, "controller": "CCC"},
                    {"province": 50024, "controller": "AAA"}],
                    "victory_points": [{"province": 50021, "value": 10.0, "controller": "BBB"},
                        {"province": 50022, "value": 5.0, "controller": "CCC"}]},
                "4003": {"state_id": 4003, "provinces": [
                    {"province": 50032, "controller": "CCC"}, {"province": 50031, "controller": "CCC"},
                    {"province": 50033, "controller": "AAA"}], "victory_points": []},
                "4006": {"state_id": 4006, "provinces": [
                    {"province": 50061, "controller": "DDD"}, {"province": 50062, "controller": "BBB"}],
                    "victory_points": [{"province": 50061, "value": 3.0, "controller": "DDD"}]}
            },
            "supply": {"divisions": [
                {"id": "a1", "army": "First", "state_id": 4005, "province_id": 50051, "moving_to": null, "in_combat": false, "plan_order": 0},
                {"id": "a2", "army": "First", "state_id": 4005, "province_id": 50051, "moving_to": null, "in_combat": false, "plan_order": 0},
                {"id": "a3", "army": "First", "state_id": 4005, "province_id": 50052, "moving_to": null, "in_combat": false, "plan_order": 0},
                {"id": "a4", "army": "First", "state_id": 4005, "province_id": 50052, "moving_to": null, "in_combat": false, "plan_order": 0},
                {"id": "a5", "army": "First", "state_id": 4005, "province_id": 50052, "moving_to": null, "in_combat": false, "plan_order": 0},
                {"id": "a6", "army": "First", "state_id": 4005, "province_id": 50052, "moving_to": null, "in_combat": false, "plan_order": 0},
                {"id": "a7", "army": "First", "state_id": 4005, "province_id": 50052, "moving_to": null, "in_combat": false, "plan_order": 0},
                {"id": "a8", "army": "First", "state_id": 4005, "province_id": 50052, "moving_to": null, "in_combat": false, "plan_order": 0}]},
            "reach_island": {"states": [{"state_id": 4004, "own_border_provinces": [],
                "ports": [{"province": 50059, "state_id": 4005}],
                "armies": [{"army": "First", "division_ids": [], "distance": null, "land_route": false,
                    "path": null, "path_missing": "no land path from any division (another landmass: by sea)",
                    "reachable_count": 0, "unplaced": 0}]}]}
        })
    }

    /// The invented map's moment with only `lost` of its lost states (4001, 4002, 4003) still
    /// lost: the others ours again (their provinces, the war read's rows, the monitor's issues);
    /// orders answered as live.
    fn inv_lost(m: &mut Moment, lost: &[i64]) {
        m.tools.as_live.set(true);
        let mine = m.tools.tag.clone();
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"].as_i64().is_some_and(|x| lost.contains(&x)));
                }
                // (the enemy counted on our states that are ours again is gone with them)
                if let Some(m) = body["enemy_divisions_by_province"].as_object_mut() {
                    m.retain(|k, _| {
                        k.parse::<i64>()
                            .map_or(true, |x| !(4001..=4004).contains(&x) || lost.contains(&x))
                    });
                }
            }
        }
        for r in m.tools.states["states"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            let id = r["state_id"].as_i64().unwrap_or(0);
            if [4001, 4002, 4003, 4004].contains(&id) && !lost.contains(&id) {
                r["controller"] = json!(mine);
                for p in r["provinces"].as_array_mut().into_iter().flatten() {
                    p["controller"] = json!(mine);
                }
            }
        }
        m.state.issues.open.retain(|i| {
            !text(&i["key"]).starts_with("own_state_enemy_held:")
                || text(&i["key"])
                    .rsplit(':')
                    .next()
                    .and_then(|x| x.parse::<i64>().ok())
                    .is_some_and(|x| lost.contains(&x))
        });
    }

    /// The orders of `acts[from..]`.
    fn acts_from(m: &Moment, from: usize) -> Vec<(String, Value)> {
        m.tools.acts.borrow()[from..].to_vec()
    }

    /// Every division row of `ids`: standing on `p` in `st`, out of battle, not moving.
    fn stand(m: &mut Moment, ids: &[String], p: i64, st: i64) {
        set_rows(m, &|d: &mut Value| {
            if ids.contains(&text(&d["id"]).to_string()) {
                d["province_id"] = json!(p);
                d["state_id"] = json!(st);
                d["moving_to"] = Value::Null;
                d["in_combat"] = json!(false);
            }
        });
    }

    /// `st` of the invented map lost to `tag` with `n` enemy divisions (war read, provinces).
    fn inv_lose(m: &mut Moment, st: i64, tag: &str, n: f64) {
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"] != json!(st));
                    rows.push(
                        json!({"state_id": st, "controller": tag, "enemy_divisions": n,
                        "own_divisions": 0}),
                    );
                }
            }
        }
        for r in m.tools.states["states"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if r["state_id"] == json!(st) {
                r["controller"] = json!(tag);
                for p in r["provinces"].as_array_mut().into_iter().flatten() {
                    p["controller"] = json!(tag);
                }
            }
        }
    }

    /// `st` of the invented map ours again.
    fn inv_regain(m: &mut Moment, st: i64) {
        let mine = m.tools.tag.clone();
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"] != json!(st));
                }
                if let Some(m) = body["enemy_divisions_by_province"].as_object_mut() {
                    m.remove(&st.to_string());
                }
            }
        }
        for r in m.tools.states["states"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if r["state_id"] == json!(st) {
                r["controller"] = json!(mine);
                for p in r["provinces"].as_array_mut().into_iter().flatten() {
                    p["controller"] = json!(mine);
                }
            }
        }
    }

    /// ITEM 3 (coordinator 9, 07:47): the own-soil chain on the invented map (AAA; BBB and CCC
    /// at war with us; nothing named from the German beds), 4002 alone lost (victory point
    /// 2021): the strike commits its need from the armies whose order does not retake (First,
    /// a front; Third, none), never from Second (an area defence) while they suffice; each
    /// army attacks from its own direction over own ground (First from 2053); the empty own
    /// state 4007 beside the lost ground gets a screen by move from an army that does not
    /// retake, recorded as 4002's.
    #[test]
    fn invented_chain_first_tick_sources_directions_and_screen() {
        let (m, _, errors) = ticks_filled(INVENTED, &|m| inv_lost(m, &[4002]), 0, LIVE_L0D_EVERY);
        let line = m
            .state
            .oblige
            .issued
            .get(&4002)
            .cloned()
            .unwrap_or_default();
        let struck: Vec<&String> = m
            .state
            .oblige
            .strikers
            .iter()
            .filter(|(_, t)| **t == 4002)
            .map(|(d, _)| d)
            .collect();
        let from_second = struck.iter().any(|d| d.starts_with('s'));
        let screen = m.tools.sent("hoi4_army_move").into_iter().any(|a| {
            a["state_id"] == json!(4007)
                && a["army"] != json!("Second")
                && strings(&a, "divisions")
                    .iter()
                    .all(|d| m.state.oblige.screens.get(d.as_str()) == Some(&4002))
        });
        assert!(
            errors.is_empty()
                && struck.len() >= 6
                && !from_second
                && line.contains("First attacks 2021 from [2053]")
                && screen,
            "{errors:?}; struck {struck:?}; screen {screen}\n{line}\n{}",
            m.acts_said()
        );
    }

    /// REVIEW H1 (coordinator 9, 09:20; REVIEW-OWN-SOIL-1210 H1): a strike's record ends when
    /// its state is ours again. Before, judge_attacks never ended a strike, so the retaken
    /// state stayed owned by own soil for the rest of the campaign (every other lane's front,
    /// offensive or area defence onto it refused) and a second loss counted the old force.
    /// Here: 4002 struck, then ours again; a day on, no record holds it, another lane's area
    /// defence over it reaches the tools, and when it is lost again the new strike's record is
    /// new.
    #[test]
    fn h1_a_retaken_state_is_no_longer_owned_and_a_second_loss_starts_afresh() {
        let (mut m, _, _) = ticks_filled(INVENTED, &|m| inv_lost(m, &[4002]), 0, LIVE_L0D_EVERY);
        let struck = m
            .state
            .oblige
            .attacks
            .values()
            .any(|a| a.kind == "strike" && a.states.contains(&4002));
        inv_regain(&mut m, 4002);
        m.now += DAY;
        m.ticks(0, LIVE_L0D_EVERY);
        let stale: Vec<String> = m
            .state
            .oblige
            .attacks
            .iter()
            .filter(|(_, a)| a.states.contains(&4002))
            .map(|(k, a)| format!("{k}: {} {:?}", a.kind, a.states))
            .collect();
        let n = m.tools.acts.borrow().len();
        let (_, why) = m
            .state
            .act(
                &m.tools,
                "lease",
                "hoi4_army_area_defense",
                json!({"army": "Third", "states": [4002, 4005]}),
                "w",
            )
            .unwrap();
        let reached = m.tools.acts.borrow().len() > n;
        let regained_at = m.now;
        inv_lose(&mut m, 4002, "BBB", 2.0);
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let old: Vec<GameHour> = m
            .state
            .oblige
            .attacks
            .values()
            .filter(|a| a.states.contains(&4002) && a.at < regained_at)
            .map(|a| a.at)
            .collect();
        assert!(
            struck && stale.is_empty() && reached && old.is_empty(),
            "struck {struck}; records still on 4002 after the retake {stale:?}; another lane's \
             area defence reached the tools {reached} ({why}); records older than the second \
             loss {old:?}"
        );
    }

    /// REVIEW H2 (coordinator 9, 09:20; REVIEW-OWN-SOIL-1210 H2): the war lane is told which
    /// states own soil owns. Before, its liberation loop still sent its nearest army at a state
    /// a strike owned; every order was refused and the army was starved. And an area defence
    /// naming one owned state among others was refused whole. Here, 4002 is struck by First:
    /// over a game day no order of the war lane is refused for ownership (it never aims at
    /// 4002), and another lane's area defence over [4002, 4005] reaches the game with 4005 only.
    #[test]
    fn h2_the_war_lane_leaves_owned_states_and_an_area_defence_drops_them() {
        let (mut m, mut lines, _) =
            ticks_filled(INVENTED, &|m| inv_lost(m, &[4002]), 0, LIVE_L0D_EVERY);
        m.now += DAY;
        let (more, _) = m.ticks(0, LIVE_L0D_EVERY);
        lines.extend(more);
        let refused: Vec<&String> = lines
            .iter()
            .filter(|l| l.contains("owned_by_own_soil"))
            .collect();
        let n = m.tools.acts.borrow().len();
        let (ok, why) = m
            .state
            .act(
                &m.tools,
                "lease",
                "hoi4_army_area_defense",
                json!({"army": "Third", "states": [4002, 4005]}),
                "w",
            )
            .unwrap();
        let sent: Vec<Value> = m.tools.acts.borrow()[n..]
            .iter()
            .filter(|(t, _)| t == "hoi4_army_area_defense")
            .map(|(_, a)| a["states"].clone())
            .collect();
        let owned = m.state.oblige.owned_states().contains(&4002);
        assert!(
            owned && refused.is_empty() && sent == vec![json!([4005])],
            "4002 owned {owned}; war-lane lines refused for ownership {refused:?}; area defence \
             sent {sent:?} ({ok} {why})"
        );
    }

    /// The invented map with only Second (an area defence) free and 4002 lost, its strike
    /// divisions standing in 4002, one game day on: 4002's temporary army holds Second's
    /// divisions.
    fn inv_temp_army() -> Moment {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                busy_but(m, &["Second"]);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let struck: Vec<String> = m
            .state
            .oblige
            .strikers
            .iter()
            .filter(|(_, t)| **t == 4002)
            .map(|(d, _)| d.clone())
            .collect();
        stand(&mut m, &struck, 2024, 4002);
        m.now += DAY;
        m.ticks(0, LIVE_L0D_EVERY);
        m
    }

    /// REVIEW H3 (coordinator 9, 09:20; REVIEW-OWN-SOIL-1210 H3): a restart keeps the chain.
    /// Before, the temporary armies, strikers, screens and held divisions were not saved: after
    /// a server restart a temporary army kept Second's divisions for ever. Here, the executor's
    /// memory is saved and taken back by a fresh state; when 4002 is ours again the temporary
    /// army's divisions go back into Second by a detach that reaches the game.
    #[test]
    fn h3_a_restart_keeps_the_temporary_army_and_returns_it() {
        let mut m = inv_temp_army();
        let temp = m
            .state
            .oblige
            .temp_armies
            .get(&4002)
            .cloned()
            .unwrap_or_default();
        let saved = m.state.memory(m.now);
        let mut fresh = State::default();
        fresh.restore(&saved, m.now);
        m.state = fresh;
        inv_regain(&mut m, 4002);
        let n = m.tools.acts.borrow().len();
        m.now += DAY;
        m.ticks(0, LIVE_L0D_EVERY);
        let back: Vec<String> = acts_from(&m, n)
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_detach"
                    && a["army"] == json!(temp.name)
                    && a["into"] == json!("Second")
            })
            .flat_map(|(_, a)| strings(a, "divisions"))
            .collect();
        let held: Vec<String> = temp.home.values().flatten().cloned().collect();
        assert!(
            !temp.name.is_empty()
                && !held.is_empty()
                && held.iter().all(|d| back.contains(d))
                && m.state.oblige.temp_armies.is_empty(),
            "temporary army {} held {held:?}; sent back after the restart {back:?}\n{}",
            temp.name,
            m.acts_said()
        );
    }

    /// REVIEW H3: an earlier save loaded while the server runs (the game hour goes back) drops
    /// the chain's records, and the temporary army it made goes home once by a detach that
    /// reaches the game, not left standing.
    #[test]
    fn h3_an_earlier_save_loaded_while_running_sends_the_temporary_army_home() {
        let mut m = inv_temp_army();
        let temp = m
            .state
            .oblige
            .temp_armies
            .get(&4002)
            .cloned()
            .unwrap_or_default();
        let n = m.tools.acts.borrow().len();
        // (the loaded game still has the temporary army: the roster reads list it)
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_armies" {
                if let Some(rows) = body["armies"].as_array_mut() {
                    rows.push(json!({"army": temp.name, "division_count": 8}));
                }
            }
        }
        m.now -= 2 * DAY;
        m.ticks(0, LIVE_L0D_EVERY);
        let back: Vec<String> = acts_from(&m, n)
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_detach"
                    && a["army"] == json!(temp.name)
                    && a["into"] == json!("Second")
            })
            .flat_map(|(_, a)| strings(a, "divisions"))
            .collect();
        let held: Vec<String> = temp.home.values().flatten().cloned().collect();
        assert!(
            !temp.name.is_empty() && !held.is_empty() && held.iter().all(|d| back.contains(d)),
            "temporary army {} held {held:?}; sent home after the rewind {back:?}\n{}",
            temp.name,
            m.acts_said()
        );
    }

    /// REVIEW H4 and M3 (coordinator 9, 09:20; REVIEW-OWN-SOIL-1210 H4, M3): the sequel into a
    /// state that already has its own temporary army joins it. Before, the moving army's
    /// record was dropped (entry().or_insert) while its divisions moved on under its name, and
    /// were never returned; and the screens of the retaken state went on with the strike,
    /// uncounted. Here 4002's temporary army holds Second's divisions; 4003 (beside it) is
    /// lost with a temporary army of its own (a precondition: Army 9, holding Second's s9);
    /// 4002 is ours again: the divisions that struck go into 4003's army by a detach that reaches
    /// the game, the screens go home to Second, and no division is left in an army no record
    /// knows.
    #[test]
    fn h4_the_sequel_into_a_state_with_its_own_temporary_army_joins_it() {
        let mut m = inv_temp_army();
        let t2 = m
            .state
            .oblige
            .temp_armies
            .get(&4002)
            .cloned()
            .unwrap_or_default();
        let strikers: Vec<String> = m
            .state
            .oblige
            .strikers
            .iter()
            .filter(|(_, t)| **t == 4002)
            .map(|(d, _)| d.clone())
            .collect();
        let screens: Vec<String> = t2
            .home
            .values()
            .flatten()
            .filter(|d| !strikers.contains(d))
            .cloned()
            .collect();
        inv_lose(&mut m, 4003, "CCC", 1.0);
        let mut home = std::collections::BTreeMap::new();
        home.insert("Second".to_string(), vec!["s9".to_string()]);
        m.state.oblige.temp_armies.insert(
            4003,
            plan_oblige::TempArmy {
                name: "Army 9".into(),
                home,
                fronted: true,
            },
        );
        inv_regain(&mut m, 4002);
        let n = m.tools.acts.borrow().len();
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let acts = acts_from(&m, n);
        let joined: Vec<String> = acts
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_detach"
                    && a["army"] == json!(t2.name)
                    && a["into"] == json!("Army 9")
            })
            .flat_map(|(_, a)| strings(a, "divisions"))
            .collect();
        let home_again: Vec<String> = acts
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_detach"
                    && a["army"] == json!(t2.name)
                    && a["into"] == json!("Second")
            })
            .flat_map(|(_, a)| strings(a, "divisions"))
            .collect();
        let known: Vec<String> = m
            .state
            .oblige
            .temp_armies
            .values()
            .flat_map(|t| t.home.values().flatten().cloned())
            .collect();
        let lost: Vec<&String> = t2
            .home
            .values()
            .flatten()
            .filter(|d| !known.contains(d) && !home_again.contains(d))
            .collect();
        assert!(
            !t2.name.is_empty()
                && !strikers.is_empty()
                && strikers.iter().all(|d| joined.contains(d))
                && screens.iter().all(|d| home_again.contains(d))
                && lost.is_empty(),
            "4002's army {} (strikers {strikers:?}, screens {screens:?}); joined Army 9 \
             {joined:?}; sent home {home_again:?}; in no record {lost:?}\n{}",
            t2.name,
            m.acts_said()
        );
    }

    /// C13 PLAYER TOOL CONTRACT (coordinator 9, 09:16): the tool list the playing agent reads
    /// (the playbook skill's tools.schema.json) is exactly what the server lists now
    /// (`--list-tools`, the same list tools/list starts from), name for name, and every tool
    /// the executor sends (`RECEIPT_TOOLS`) is one of them: the player is never shown a tool the
    /// server cannot call, nor the executor one the player cannot see.
    #[test]
    fn c13_the_players_tool_list_is_what_the_server_lists_now() {
        let listed: std::collections::BTreeSet<String> = crate::protocol::list_tools_offline()
            ["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../skills/hoi4-campaign-playbook/tools.schema.json");
        let skill: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let shown: std::collections::BTreeSet<String> = skill["tools"]
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        let unlisted: Vec<&String> = shown.difference(&listed).collect();
        let unshown: Vec<&String> = listed.difference(&shown).collect();
        let unsent: Vec<&&str> = super::RECEIPT_TOOLS
            .iter()
            .filter(|t| !listed.contains(**t))
            .collect();
        assert!(
            !listed.is_empty() && unlisted.is_empty() && unshown.is_empty() && unsent.is_empty(),
            "shown to the player but not listed by the server: {unlisted:?}; listed but not \
             shown: {unshown:?}; sent by the executor but not listed: {unsent:?}"
        );
    }

    /// NEXT 1a (coordinator 9, 08:50; the invented map: while First's strike ran on 4002 the
    /// generic war lane gave Second a front and an offensive on 4002 and executed them): an
    /// own-soil operation owns its lost states; no other lane orders an army onto a state it
    /// holds until it closes (the plan operations' ownership, the other way round).
    ///
    /// GATES AUDIT E1 (coordinator 9, 10 Dec): read from the responsive game. While 4002 is
    /// enemy-held, no army in the game carries an army-wide order (front, offensive, area
    /// defence) onto 4002; the strike's divisions stand in 4002 and it flips by the game's rule;
    /// afterwards the divisions are back on First's front, and the player was sent the duty.
    #[test]
    fn next1a_no_other_lane_orders_onto_a_state_an_own_soil_operation_holds() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        let mut onto: Vec<String> = Vec::new();
        let mut stood = 0;
        for _ in 0..6 {
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            m.now += DAY;
            let g = m.game();
            if g.ours(4002) {
                continue;
            }
            stood = stood.max(g.standing_in(4002).len());
            for (n, a) in &g.armies {
                for o in &a.plan {
                    let on = o["state_id"] == json!(4002)
                        || list(o, "offensives")
                            .iter()
                            .any(|f| f["state_id"] == json!(4002))
                        || o["states"]
                            .as_array()
                            .is_some_and(|s| s.contains(&json!(4002)));
                    if on {
                        onto.push(format!("{n}: {o}"));
                    }
                }
            }
        }
        let g = m.game();
        let front: i64 = 11;
        let off_front: Vec<String> = g
            .of_army("First")
            .into_iter()
            .filter(|d| g.divisions[d].plan_order != front)
            .collect();
        let sent: Vec<String> = g
            .delivered
            .iter()
            .map(|w| text(&w["reason"]).to_string())
            .collect();
        assert!(
            onto.is_empty()
                && stood > 0
                && g.ours(4002)
                && off_front.is_empty()
                && sent.iter().any(|r| r.contains("4002")),
            "army-wide orders onto 4002 in the game while it was held: {onto:?}; most of ours \
             standing in it {stood}; ours at the end {}; First's divisions off its front {off_front:?}; \
             sent to the player {sent:?}\n{}",
            g.ours(4002),
            m.acts_said()
        );
    }

    /// NEXT 1b (coordinator 9, 08:50; the invented map: Second's two spare divisions both
    /// screened 4001 and left 4007 short): screens are spread over the bordering states before
    /// any state gets a second one (in the order of what each holds, then of the enemy counted).
    ///
    /// GATES AUDIT B and REVIEW M2 (coordinator 9, 10 Dec): read from the responsive game. With
    /// only Second (an area defence) free, its screens go by detach into 4002's temporary
    /// army; two days on, a division of ours stands in 4001 and one in 4007 (each screened
    /// state holds a screen), and none of them was taken back by Second's area defence.
    #[test]
    fn next1b_screens_are_spread_before_any_state_gets_a_second() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                busy_but(m, &["Second"]);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        for _ in 0..2 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
        }
        let g = m.game();
        let in_4001 = g.standing_in(4001);
        let in_4007 = g.standing_in(4007);
        let second: Vec<String> = (1..=10).map(|i| format!("s{i}")).collect();
        let screens = |v: &[String]| v.iter().filter(|d| second.contains(d)).count();
        assert!(
            screens(&in_4001) >= 1 && screens(&in_4007) >= 1,
            "standing in 4001 {in_4001:?}, in 4007 {in_4007:?}\n{}",
            m.acts_said()
        );
    }

    /// REVIEW-OWN-SOIL M6 (coordinator 9, 10 Dec): a temporary army takes orders only from the
    /// own-soil chain. Second and Third free, 4002 lost: Third (no standing order) strikes and
    /// Second's screens make the temporary army, which then holds screens only (no strike, so
    /// detachment_in_force does not keep the other lanes off it); through
    /// four game days no order of another lane names it (no front, offensive, execute, area
    /// defence or any other army-wide order but its own front on its lost state, no
    /// motorisation), so its strike and screens stay where the chain put them.
    #[test]
    fn m6_no_other_lane_orders_a_temporary_army() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                busy_but(m, &["Second", "Third"]);
                // (a temporary army as large as any the war lane drives)
                m.plan["war"]["min_army"] = json!(1);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        let temp: Vec<String> = m
            .game()
            .armies
            .keys()
            .filter(|a| a.starts_with("Army "))
            .cloned()
            .collect();
        // (on this bed no other lane drives an army while the strike runs: the order another
        // lane would send, a war-lane front on 4010, goes through the executor's guard as that
        // lane sends it, and the game is read)
        let name = temp.first().cloned().unwrap_or_default();
        let (ok, why) = m
            .state
            .act(
                &m.tools,
                "l",
                "hoi4_army_front",
                json!({"army": name, "state_id": 4010}),
                "w",
            )
            .unwrap_or((true, String::new()));
        let fronted = m.game().armies.get(&name).is_some_and(|a| {
            a.plan
                .iter()
                .any(|o| o["kind"] == json!("front") && o["state_id"] == json!(4010))
        });
        assert!(
            !ok && !fronted,
            "a war-lane front for the temporary army {name}: {ok} {why}; in the game {fronted}"
        );
        for _ in 0..4 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
        }
        let foreign: Vec<(String, Value)> = acts_from(&m, 0)
            .into_iter()
            .filter(|(t, a)| {
                temp.iter().any(|n| {
                    a["army"] == json!(n)
                        || a["armies"]
                            .as_array()
                            .is_some_and(|x| x.contains(&json!(n)))
                }) && !(t == "hoi4_army_detach"
                    || (t == "hoi4_army_move" && a["divisions"].is_array())
                    || (t == "hoi4_army_front" && a["state_id"] == json!(4002)))
            })
            .collect();
        assert!(
            !temp.is_empty() && foreign.is_empty(),
            "temporary armies {temp:?}; orders of other lanes naming them {foreign:?}"
        );
    }

    /// REVIEW-OWN-SOIL M5 (coordinator 9, 10 Dec): the position is judged on what is free. 4002
    /// lost and struck (its strike and screens committed), then 4001 beside it (30 counted) and
    /// the isle 4004 lost too (two groups): the position finding reached the player, and what it says can be given leaves out
    /// every division the chain already holds (strike, screens, garrisons, temporary armies).
    #[test]
    fn m5_the_position_counts_only_divisions_the_chain_does_not_hold() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        inv_lose(&mut m, 4001, "BBB", 30.0);
        inv_lose(&mut m, 4004, "CCC", 1.0);
        m.game().flip_at(m.now + 1, 4001, "BBB", 30.0);
        m.game().flip_at(m.now + 1, 4004, "CCC", 1.0);
        let o = &m.state.oblige;
        let committed: HashSet<String> = o
            .screens
            .keys()
            .chain(o.garrison.keys())
            .chain(o.strikers.keys())
            .cloned()
            .collect();
        let total = m.game().divisions.len();
        m.now += LIVE_L0D_EVERY;
        m.ticks(DAY, LIVE_L0D_EVERY);
        let found: Vec<Value> = m
            .game()
            .delivered
            .iter()
            .filter(|w| w["rule"] == json!("own_soil_position"))
            .cloned()
            .collect();
        let can_give = found
            .last()
            .and_then(|w| w["evidence"]["can_give"].as_u64())
            .unwrap_or(u64::MAX) as usize;
        assert!(
            !committed.is_empty() && !found.is_empty() && can_give + committed.len() <= total,
            "committed {} of {total}; position findings {}; can give {can_give}: {:?}",
            committed.len(),
            found.len(),
            found.last().map(|w| w["evidence"].clone())
        );
    }

    /// Ours standing in or marching into `st` in the game.
    fn toward(m: &Moment, st: i64) -> usize {
        let g = m.game();
        let provinces: HashSet<i64> = g
            .states
            .get(&st)
            .map(|s| s.provinces.iter().copied().collect())
            .unwrap_or_default();
        g.divisions
            .values()
            .filter(|d| {
                provinces.contains(&d.province)
                    || d.moving_to.is_some_and(|p| provinces.contains(&p))
            })
            .count()
    }

    /// D13 / F31 ON THE RESPONSIVE GAME (register leftovers; w16a: units entered 763 after the
    /// detachment, the count went 0 -> 6 and the next decision came 5.7 game days later). The
    /// invented bed: 4002 lost with no enemy counted, so a detachment goes in. A day later the
    /// enemy's count there rises to 6 in the game. Within a game day more of ours stand in or
    /// march into 4002 in the game than before the rise (the group decided again with the count).
    #[test]
    fn d13_f31_a_count_that_rises_is_answered_within_a_day() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                let ctrl = text(
                    &list(&m.tools.states, "states")
                        .iter()
                        .find(|r| r["state_id"] == json!(4002))
                        .cloned()
                        .unwrap_or(Value::Null)["controller"],
                )
                .to_string();
                inv_lose(m, 4002, &ctrl, 0.0);
                m.game_on();
                m.game().flip_ratio = 1.0e6;
            },
            0,
            LIVE_L0D_EVERY,
        );
        m.now += DAY;
        m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
        let before = toward(&m, 4002);
        let ctrl = m.game().states[&4002].controller.clone();
        let at = m.now + 1;
        m.game().flip_at(at, 4002, &ctrl, 6.0);
        m.now += DAY;
        m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
        let after = toward(&m, 4002);
        assert!(
            before > 0 && after > before,
            "ours toward 4002 before the count rose {before}, a day after {after}\n{}",
            m.acts_said()
        );
    }

    /// REFUSAL CODES (REVIEW-WAR-LANE item 4: `unknown_division` matched nowhere), on the
    /// responsive game, invented map: only Second free, 4002 lost; its strike goes as the
    /// temporary army. One of the strike's divisions is then destroyed in the game. Once 4002 is
    /// ours again, the temporary army's divisions go home: within six game days no temporary army
    /// is left and Second holds its nine divisions. Before, the return named the destroyed
    /// division, was refused every time, and the temporary army never went home.
    #[test]
    fn refusal_a_division_gone_leaves_the_records_and_the_rest_go_home() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                busy_but(m, &["Second"]);
                m.game_on();
                // (the five left hold 4002 against its count: the flip is not this item's)
                m.game().flip_ratio = 1.0;
            },
            0,
            LIVE_L0D_EVERY,
        );
        let victim = {
            let g = m.game();
            g.divisions
                .iter()
                .find(|(_, d)| d.army.starts_with("Army "))
                .map(|(id, _)| id.clone())
        };
        let Some(victim) = victim else {
            panic!("no temporary army in the game\n{}", m.acts_said());
        };
        m.game().divisions.remove(&victim);
        let mut back = false;
        for _ in 0..6 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            back |= m.game().ours(4002);
        }
        let g = m.game();
        let left: Vec<String> = g
            .armies
            .keys()
            .filter(|a| a.starts_with("Army "))
            .cloned()
            .collect();
        let home = g.of_army("Second").len();
        assert!(
            back && left.is_empty() && home == 9,
            "{victim} destroyed; 4002 ours again {back}; temporary armies left {left:?}; Second \
             holds {home}\n{}",
            m.acts_said()
        );
    }

    /// REFUSAL CODES: every code the war-lane review found matched by no step has its handling
    /// or the reason it needs none, and the codes that say an army or a division is gone clean.
    #[test]
    fn refusal_every_unmatched_code_has_its_handling() {
        let review = [
            "already_in_army",
            "army_full",
            "army_unknown",
            "no_such_army",
            "unknown_division",
            "no_such_division",
            "no_own_divisions",
            "divisions_not_isolated",
            "divisions_not_together",
            "target_not_in_state",
            "source_not_coastal",
            "invalid_army_type",
            "paradrop_refused",
            "paradrop_unvalidated",
            "inproc_channel",
            "inproc_queue_wait",
            "inproc_refused",
            "unexpected_dialog",
            "ambiguous_commander",
            "air_base_unknown",
            "fleet_unknown",
            "task_force_unknown",
            "region_unknown",
            "torn_read",
        ];
        let missing: Vec<&str> = review
            .iter()
            .copied()
            .filter(|c| {
                !REFUSAL_HANDLING
                    .iter()
                    .any(|(k, h)| k == c && !h.is_empty())
            })
            .collect();
        let mut state = State::default();
        state.war_assign.insert("Gone".into(), 7);
        state.layout.insert("strike_north".into(), "Gone".into());
        let forgot = state.refusal_cleanup(
            "hoi4_army_front",
            &json!({"army": "Gone", "state_id": 7}),
            "no_such_army: no army named Gone",
        );
        assert!(
            missing.is_empty()
                && forgot.as_deref() == Some("Gone")
                && !state.war_assign.contains_key("Gone")
                && state.layout.is_empty(),
            "codes without handling {missing:?}; forgot {forgot:?}"
        );
    }

    /// REVIEW-OWN-SOIL M4 (b) (holds), on the responsive game, invented map: two lost groups,
    /// 4003 and 4008, one enemy division counted in each; the game never flips them (its flip
    /// ratio out of reach), so no state is retaken and the position is stuck after the one-day
    /// attack window. The position finding names a held group; within the next two windows
    /// orders onto that group reach the game (the force moved on to it). Before, the group that
    /// took nothing stayed the only one attacked.
    #[test]
    fn m4_a_stuck_position_moves_the_force_on_to_the_held_group() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4003]);
                inv_lose(m, 4003, "BBB", 9.0);
                inv_lose(m, 4008, "BBB", 9.0);
                inv_lose(m, 4007, "BBB", 9.0);
                m.plan["obliged"]["attack_window_days"] = json!(1);
                m.game_on();
                m.game().flip_ratio = 1.0e6;
            },
            0,
            LIVE_L0D_EVERY,
        );
        let mut held: Option<Vec<i64>> = None;
        for _ in 0..8 {
            m.now += DAY / 2;
            m.ticks(DAY / 2 - 6, 6);
            held = m
                .game()
                .delivered
                .iter()
                .rev()
                .find(|w| w["rule"] == json!("own_soil_position"))
                .map(|w| ints(&w["evidence"]["held"][0]));
            if held.is_some() {
                break;
            }
        }
        let Some(held) = held else {
            panic!(
                "no position finding; strikers {:?}; staged {:?}; attacks {:?}; done {:?}; outcomes {:?}\n{}",
                m.state.oblige.strikers,
                m.state.oblige.staged.iter().map(|(k, v)| (*k, v.divisions.clone(), v.until, v.attacked)).collect::<Vec<_>>(),
                m.state.oblige.attacks.iter().map(|(k, a)| (*k, a.kind.clone(), a.at, a.armies.clone())).collect::<Vec<_>>(),
                m.state.done.keys().filter(|k| k.contains("400")).collect::<Vec<_>>(),
                m.outcomes().iter().filter(|r| r["outcome"] != json!("measured")).map(|r| format!("{} {} {}", r["hour"], text(&r["outcome"]), text(&r["reason"]).chars().take(300).collect::<String>())).collect::<Vec<_>>(),
                m.acts_said()
            );
        };
        let mark = m.tools.acts.borrow().len();
        let at = m.now;
        for _ in 0..8 {
            m.now += DAY / 2;
            m.ticks(DAY / 2 - 6, 6);
        }
        let provinces: HashSet<i64> = {
            let g = m.game();
            held.iter()
                .filter_map(|s| g.states.get(s))
                .flat_map(|s| s.provinces.clone())
                .collect()
        };
        let onto = m.tools.acts.borrow()[mark..]
            .iter()
            .filter(|(n, a)| {
                n.starts_with("hoi4_army_")
                    && (a["state_id"].as_i64().is_some_and(|s| held.contains(&s))
                        || a["province_id"]
                            .as_i64()
                            .is_some_and(|p| provinces.contains(&p)))
            })
            .count();
        assert!(
            onto > 0,
            "held {held:?} at {at}: orders onto it in the next two windows {onto}; issued {:?}; \
             attacks {:?}; outcomes {:?}\n{}",
            m.state.oblige.issued,
            m.state
                .oblige
                .attacks
                .iter()
                .map(|(k, a)| (*k, a.kind.clone(), a.at, a.armies.clone()))
                .collect::<Vec<_>>(),
            m.outcomes()
                .iter()
                .filter(|r| r["outcome"] != json!("measured")
                    && !text(&r["reason"]).starts_with("no executor"))
                .map(|r| format!(
                    "{} {}",
                    r["hour"],
                    text(&r["reason"]).chars().take(900).collect::<String>()
                ))
                .collect::<Vec<_>>(),
            m.acts_said()
        );
    }

    /// F75 (live zre1/zre2/zrl1, round -zr; HIGH): the own-soil issue was the 11th or 12th
    /// packet, 7 to 9 game days after the loss, behind checkpoint_missed, no_national_focus and
    /// army_without_order. The gate read `deliver_wakes` (the executor's own alarms); the live
    /// count read the monitor's escalation stream; the player is sent the feed's wake list
    /// (`wake_list`, now also written to stderr as `[wake]` each time its head changes, so a live
    /// run measures the path the gate reads). The invented bed with zre1's open issues as the
    /// monitor wrote them (checkpoint_missed high, no_national_focus, army_without_order high,
    /// threatened_state_undefended high) and 4002 lost: at the first tick after the loss the
    /// wake list's first row is the own-soil duty of 4002, and the `[wake]` head says so.
    #[test]
    fn f75_the_own_soil_duty_heads_the_wake_the_player_is_sent() {
        let (m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                for (id, key, class, sev, lane, text) in [
                    (
                        "I0036",
                        "checkpoint_missed:cp_1936_end",
                        "gameplay",
                        "high",
                        "construction",
                        "checkpoint cp_1936_end is past and not met; the plan says: revise",
                    ),
                    (
                        "I0015",
                        "game_alert:no_national_focus:no_national_focus",
                        "idling",
                        "low",
                        "focus",
                        "the game flags no_national_focus",
                    ),
                    (
                        "I0088",
                        "army_without_order:Army 9",
                        "idling",
                        "high",
                        "war",
                        "army Army 9 has no front, offensive or hold order",
                    ),
                    (
                        "I0003",
                        "threatened_state_undefended:4005",
                        "gameplay",
                        "high",
                        "war",
                        "own state 4005 borders the enemy undefended",
                    ),
                ] {
                    m.state.issues.open.insert(
                        0,
                        json!({"id": id, "key": key, "class": class,
                        "severity": sev, "lane": lane, "text": text, "state": "open"}),
                    );
                }
            },
            0,
            LIVE_L0D_EVERY,
        );
        let wake = wake_list(&m.state, &m.tools, &m.plan, m.now);
        let first = wake.first().cloned().unwrap_or(Value::Null);
        let head = super::wake_head(&wake);
        assert!(
            text(&first["subject"]) == "4002" && head.starts_with("own_state_enemy_held:4002"),
            "first row {first}; head {head}; all {:?}",
            wake.iter()
                .map(|r| format!(
                    "{} {} {}",
                    text(&r["kind"]),
                    text(&r["class"]),
                    text(&r["subject"])
                ))
                .collect::<Vec<_>>()
        );
    }

    /// F74 (live zre1, round -zr; HIGH): 61 staged 12 strike divisions on its entries; the
    /// sequel from 62 then struck on into 61 and marked 61's staging attacked, so no attack
    /// order went: the 12 stood on their entries for ten days (Army 1 on 9320/11331 at every
    /// daily read) and 61 stayed lost. On the responsive game, invented map (no flips but the
    /// scripted ones): 4002 lost and struck; 4001 lost with 3 enemy counted, its strike stages.
    /// 4002 is ours again while 4001 still stages: within two game days every division staged
    /// for 4001 stands in or marches into 4001 in the game.
    #[test]
    fn f74_a_sequel_into_a_staging_target_does_not_cancel_its_attack() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4001]);
                inv_lose(m, 4001, "BBB", 3.0);
                m.game_on();
                m.game().flip_ratio = 1.0e6;
            },
            0,
            LIVE_L0D_EVERY,
        );
        let tag = m.game().tag.clone();
        inv_lose(&mut m, 4002, "BBB", 3.0);
        let at = m.now + 1;
        m.game().flip_at(at, 4002, "BBB", 3.0);
        m.now += 3;
        m.ticks(3, 3);
        let staged: Vec<String> = m
            .state
            .oblige
            .staged
            .get(&4001)
            .filter(|s| s.attacked.is_none())
            .map(|s| s.divisions.iter().map(|(_, d)| d.clone()).collect())
            .unwrap_or_default();
        let into_4002 = m.state.oblige.strikers.values().any(|t| *t == 4002);
        assert!(
            !staged.is_empty() && into_4002,
            "the bed: 4001 staging {staged:?}, a strike on 4002 {into_4002}; lines {:?}\n{}",
            m.state.oblige.issued,
            m.acts_said()
        );
        inv_regain(&mut m, 4002);
        let at = m.now + 1;
        m.game().flip_at(at, 4002, &tag, 0.0);
        for _ in 0..4 {
            m.now += DAY / 2;
            m.ticks(DAY / 2 - 6, 6);
        }
        let g = m.game();
        let provinces: HashSet<i64> = g.states[&4001].provinces.iter().copied().collect();
        let idle: Vec<(String, i64, Option<i64>)> = staged
            .iter()
            .filter_map(|d| {
                g.divisions
                    .get(d)
                    .map(|x| (d.clone(), x.province, x.moving_to))
            })
            .filter(|(_, p, to)| {
                !provinces.contains(p) && !to.is_some_and(|t| provinces.contains(&t))
            })
            .collect();
        drop(g);
        assert!(
            idle.is_empty(),
            "staged for 4001 {staged:?}; neither in nor marching into 4001 two days after the \
             sequel from 4002: {idle:?}\n{}",
            m.acts_said()
        );
    }

    /// REVIEW-OWN-SOIL M1 A (holds), on the responsive game, invented map: only Second free
    /// (area defence), 4002 lost; its strike goes as the temporary army. The game then drops
    /// that army (merged away: its divisions back in Second at 2051). The next strike's detach into the
    /// gone name is refused; the record ends and the strike forms a new temporary army, and
    /// within six game days 4002 is ours in the game. Before, every later detach into the gone
    /// name was refused and never sent without it.
    #[test]
    fn m1_a_temporary_army_gone_from_the_game_is_replaced() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                busy_but(m, &["Second"]);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        let gone: Vec<String> = m
            .game()
            .armies
            .keys()
            .filter(|a| a.starts_with("Army "))
            .cloned()
            .collect();
        {
            let mut g = m.game();
            // (merged away: the army is gone and its divisions are back in Second, home)
            for a in &gone {
                g.armies.remove(a);
                for d in g.divisions.values_mut().filter(|d| d.army == *a) {
                    d.army = "Second".into();
                    d.moving_to = None;
                    d.province = 2051;
                }
            }
        }
        let mut back = false;
        for _ in 0..6 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            back |= m.game().ours(4002);
        }
        let refused_into: usize = m
            .tools
            .acts
            .borrow()
            .iter()
            .filter(|(n, a)| n == "hoi4_army_detach" && gone.iter().any(|g| a["into"] == json!(g)))
            .count();
        assert!(
            !gone.is_empty() && back,
            "temporary armies dropped {gone:?}; 4002 ours again {back}; detaches into a gone one \
             {refused_into}\n{}",
            m.acts_said()
        );
    }

    /// REVIEW-OWN-SOIL M1 B (holds), on the responsive game, invented map: as above, but the
    /// game's detach answers no army name. The executor reads the army it made from the roster,
    /// so the temporary army is recorded: once 4002 is ours again in the game, Second holds its
    /// ten divisions again and no temporary army is left. Before, the divisions stood in an army
    /// no record named and never went home.
    #[test]
    fn m1_b_a_detach_answered_with_no_name_is_found_in_the_roster() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                busy_but(m, &["Second"]);
                m.game_on();
                m.game().answer_joined = false;
            },
            0,
            LIVE_L0D_EVERY,
        );
        let mut back = false;
        for _ in 0..6 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            back |= m.game().ours(4002);
        }
        let g = m.game();
        let left: Vec<String> = g
            .armies
            .keys()
            .filter(|a| a.starts_with("Army "))
            .cloned()
            .collect();
        let home = g.of_army("Second").len();
        assert!(
            back && left.is_empty() && home == 10,
            "4002 ours again {back}; temporary armies left {left:?}; Second holds {home}\n{}",
            m.acts_said()
        );
    }

    /// REVIEW-OWN-SOIL M7 (holds), on the responsive game, invented map: 4002 lost, First
    /// strikes and leaves its screens. Once a screen stands on its province the game walks it
    /// one province off (its army's order, as the area defence does live). It is sent back once
    /// and, while it marches, not again: within a game day it stands on its province in the
    /// game. Before, the recall read it farther than the province it had reached and sent it
    /// again at every check; each order restarted its march, and it never arrived.
    #[test]
    fn m7_a_screen_walking_back_is_sent_once_and_arrives() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        // until a screen stands on the province it was sent onto
        let mut placed: Option<(String, i64)> = None;
        for _ in 0..6 {
            m.now += DAY / 2;
            m.ticks(DAY / 2 - 6, 6);
            let o = &m.state.oblige;
            let on: Vec<(String, i64)> = o
                .screens
                .keys()
                .filter_map(|id| Some((id.clone(), o.sent_to.get(id)?.province)))
                .collect();
            let g = m.game();
            placed = on
                .into_iter()
                .find(|(id, p)| g.divisions.get(id).is_some_and(|d| d.province == *p));
            if placed.is_some() {
                break;
            }
        }
        let Some((id, home)) = placed else {
            panic!("no screen stood on its province\n{}", m.acts_said());
        };
        let off = m.game().neighbour(home).expect("a bordering province");
        if let Some(d) = m.game().divisions.get_mut(&id) {
            d.province = off;
            d.moving_to = None;
        }
        let mark = m.tools.acts.borrow().len();
        m.now += LIVE_L0D_EVERY;
        m.ticks(DAY, LIVE_L0D_EVERY);
        let resent = m.tools.acts.borrow()[mark..]
            .iter()
            .filter(|(n, a)| n == "hoi4_army_move" && strings(a, "divisions").contains(&id))
            .count();
        let stands = m.game().divisions.get(&id).map(|d| d.province);
        assert!(
            resent == 1 && stands == Some(home),
            "{id} walked to {off} off {home}: sent back {resent} time(s); stands on {stands:?}\n{}",
            m.acts_said()
        );
    }

    /// THE RESPONSIVE GAME, A RESTART MID-CHAIN (coordinator 9, 10 Dec; GATES AUDIT D16 and gaps;
    /// REVIEW-OWN-SOIL H3): only Second free, 4002 lost; after the first tick the game has the
    /// temporary army holding Second's strike and screens. The server restarts (a fresh state
    /// takes back the executor's memory). Within four game days 4002 is ours in the game, no
    /// temporary army is left in the game's roster, and Second holds its ten divisions again.
    #[test]
    fn game_a_restart_mid_chain_returns_the_temporary_army() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                busy_but(m, &["Second"]);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        let made: Vec<String> = m
            .game()
            .armies
            .keys()
            .filter(|a| a.starts_with("Army "))
            .cloned()
            .collect();
        let saved = m.state.memory(m.now);
        let mut fresh = State::default();
        fresh.restore(&saved, m.now);
        m.state = fresh;
        for _ in 0..4 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
        }
        let g = m.game();
        let left: Vec<String> = g
            .armies
            .keys()
            .filter(|a| a.starts_with("Army "))
            .cloned()
            .collect();
        let home = g.of_army("Second");
        assert!(
            !made.is_empty() && g.ours(4002) && left.is_empty() && home.len() == 10,
            "made {made:?}; ours {}; left {left:?}; Second holds {home:?}\n{}",
            g.ours(4002),
            m.acts_said()
        );
    }

    /// THE RESPONSIVE GAME, RETAKE THEN RE-LOSS (coordinator 9, 10 Dec; GATES AUDIT gaps: no
    /// gate drove a retake and a re-loss; REVIEW-OWN-SOIL H1): 4002 lost, First's strike retakes
    /// it in the game; a day after the flip the enemy takes it again (scripted, 3 divisions).
    /// The second loss is answered afresh: a strike stands in 4002 again and it flips back to us
    /// in the game, and the player was sent the second onset.
    #[test]
    fn game_a_state_retaken_then_lost_again_is_retaken_again() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        let mut first_flip = None;
        for _ in 0..5 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            if first_flip.is_none() && m.game().ours(4002) {
                first_flip = Some(m.now);
            }
        }
        let relost = m.now + DAY;
        m.game().flip_at(relost, 4002, "CCC", 3.0);
        let delivered_before = m.game().delivered.len();
        let mut stood_again = 0;
        for _ in 0..8 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            let g = m.game();
            if !g.ours(4002) {
                stood_again = stood_again.max(g.standing_in(4002).len());
            }
        }
        let g = m.game();
        let flips: Vec<(GameHour, i64, String)> = g.flips.clone();
        let back = flips
            .iter()
            .any(|(h, s, c)| *h > relost && *s == 4002 && *c == g.tag);
        let sent: Vec<String> = g.delivered[delivered_before..]
            .iter()
            .map(|w| text(&w["reason"]).to_string())
            .collect();
        assert!(
            first_flip.is_some()
                && stood_again > 0
                && back
                && sent.iter().any(|r| r.contains("4002")),
            "first retaken {first_flip:?}; re-lost at {relost}; most standing in it again \
             {stood_again}; flips {flips:?}; sent after the re-loss {sent:?}\n{}",
            m.acts_said()
        );
    }

    /// THE RESPONSIVE GAME (coordinator 9, 10 Dec; found by it): a strike from an army under an
    /// area defence reaches its lost state. With only Second free and 4002 lost, the strike's
    /// divisions were moved by a held move of Second; the area defence takes every division of
    /// its army back once a game day (bridge 5a49492b), so they were walked home each day and sent
    /// again, and never arrived. Here, within four game days 4002 is ours again in the game (the
    /// strike stood there for the game's flip rule) and Second's strike divisions are back in it.
    #[test]
    fn game_a_strike_from_an_area_defence_army_arrives_and_retakes() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                busy_but(m, &["Second"]);
                m.game_on();
            },
            0,
            LIVE_L0D_EVERY,
        );
        let mut stood = 0;
        for _ in 0..4 {
            m.now += DAY;
            m.ticks(DAY - LIVE_L0D_EVERY, LIVE_L0D_EVERY);
            stood = stood.max(m.game().standing_in(4002).len());
        }
        let g = m.game();
        let temps: Vec<String> = g
            .armies
            .keys()
            .filter(|a| a.starts_with("Army "))
            .cloned()
            .collect();
        let home: Vec<String> = g.of_army("Second");
        assert!(
            g.ours(4002) && temps.is_empty() && home.len() == 10,
            "ours {}; most standing in 4002 {stood}; temporary armies left {temps:?}; Second holds \
             {home:?}; flips {:?}\n{}",
            g.ours(4002),
            g.flips,
            m.acts_said()
        );
    }

    /// ITEM 3: the invented map with only Second (an area defence) free: its screens go by
    /// detach into 4002's temporary army, fronted once on 4002; its strike divisions
    /// that stand in 4002 while it is lost join that army (no second front); when 4002 is ours
    /// again each goes back to Second by a detach into it and the temporary army ends; none is
    /// put back on an order by an assign.
    ///
    /// THE RESPONSIVE GAME (coordinator 9, 10 Dec): the strike's divisions are the temporary
    /// army's from the first tick (detached, or Second's area defence walks them home), so the
    /// temporary army gets no army-wide front while the strike runs (it would take them:
    /// detachment_in_force); its screens are held by their own moves (REVIEW M2).
    #[test]
    fn invented_chain_area_defence_containment_holders_and_return() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                busy_but(m, &["Second"]);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let temp = m
            .state
            .oblige
            .temp_armies
            .get(&4002)
            .cloned()
            .unwrap_or_default();
        let into_first = m.state.oblige.screened_into.clone();
        // (Second gives 2 past the strike: one screens the capital's state 4001, the other
        // 4007, one a state before any gets a second: NEXT 1b)
        let screened = !into_first.is_empty()
            && into_first.values().all(|t| *t == 4002)
            && !temp.name.is_empty()
            && m.tools.sent("hoi4_army_move").iter().all(|a| {
                a["army"] != json!("Second")
                    || !strings(a, "divisions")
                        .iter()
                        .any(|d| m.state.oblige.screens.contains_key(d.as_str()))
            });
        let struck: Vec<String> = m
            .state
            .oblige
            .strikers
            .iter()
            .filter(|(_, t)| **t == 4002)
            .map(|(d, _)| d.clone())
            .collect();
        stand(&mut m, &struck, 2024, 4002);
        m.now += DAY;
        m.ticks(0, LIVE_L0D_EVERY);
        let t2 = m
            .state
            .oblige
            .temp_armies
            .get(&4002)
            .cloned()
            .unwrap_or_default();
        let held = !struck.is_empty()
            && struck
                .iter()
                .all(|d| t2.home.get("Second").is_some_and(|h| h.contains(d)));
        let fronts = m
            .tools
            .sent("hoi4_army_front")
            .iter()
            .filter(|a| a["army"] == json!(temp.name))
            .count();
        inv_regain(&mut m, 4002);
        let n = m.tools.acts.borrow().len();
        m.now += DAY;
        m.ticks(0, LIVE_L0D_EVERY);
        let back: Vec<String> = acts_from(&m, n)
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_detach"
                    && a["army"] == json!(temp.name)
                    && a["into"] == json!("Second")
            })
            .flat_map(|(_, a)| strings(a, "divisions"))
            .collect();
        let returned = struck.iter().all(|d| back.contains(d))
            && !m.state.oblige.temp_armies.contains_key(&4002);
        // (a division of the temporary army is put back on no order: the home army's own area
        // defence takes it when it is home; the as-live answers once sent "Army 1" an assign
        // onto Second's order 21)
        let assigned = m.tools.sent("hoi4_army_plan").iter().any(|a| {
            a["assign"].is_object()
                && strings(&a["assign"], "divisions")
                    .iter()
                    .any(|d| struck.contains(d))
        });
        assert!(
            screened && held && fronts == 0 && returned && !assigned,
            "assigned {assigned}; screened {screened} ({into_first:?}, {:?}); held {held} ({struck:?} in {t2:?}); fronts {fronts}; returned \
             {returned} ({back:?})\n{}",
            m.state.oblige.screened_into,
            m.acts_said()
        );
    }

    /// ITEM 3: the sequel on the invented map: Second (an area defence) strikes 4002; the
    /// capital's state 4001 is lost meanwhile; when 4002 is ours again the strike's divisions
    /// strike on into 4001 as the temporary army, fronted on 4001, onto its victory point 2011.
    #[test]
    fn invented_chain_sequel_goes_on_as_the_temporary_army() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                busy_but(m, &["Second"]);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let struck: Vec<String> = m
            .state
            .oblige
            .strikers
            .iter()
            .filter(|(_, t)| **t == 4002)
            .map(|(d, _)| d.clone())
            .collect();
        inv_lose(&mut m, 4001, "BBB", 2.0);
        stand(&mut m, &struck, 2021, 4002);
        m.now += DAY;
        m.ticks(0, LIVE_L0D_EVERY);
        inv_regain(&mut m, 4002);
        let n = m.tools.acts.borrow().len();
        m.now += DAY;
        m.ticks(0, LIVE_L0D_EVERY);
        let later = acts_from(&m, n);
        let temp = m
            .state
            .oblige
            .temp_armies
            .get(&4001)
            .cloned()
            .unwrap_or_default();
        let on: Vec<String> = later
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_move"
                    && a["state_id"] == json!(4001)
                    && a["army"] == json!(temp.name)
            })
            .flat_map(|(_, a)| strings(a, "divisions"))
            .collect();
        let fronted = later.iter().any(|(t, a)| {
            t == "hoi4_army_front" && a["army"] == json!(temp.name) && a["state_id"] == json!(4001)
        });
        assert!(
            !struck.is_empty()
                && !temp.name.is_empty()
                && struck.iter().all(|d| on.contains(d))
                && fronted,
            "struck {struck:?}; temp {temp:?}; on 4001 {on:?}; fronted {fronted}\n{}",
            m.acts_said()
        );
    }

    /// ITEM 3: stall handling on the invented map: First's strike divisions (First without a
    /// standing order: nothing takes them back) stand on 2053 heading for 2021, neither fighting nor coming nearer:
    /// after a game day one re-send, after another a strike_stalled finding, then nothing.
    #[test]
    fn invented_chain_a_stalled_strike_is_resent_once_then_a_finding() {
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4002]);
                busy_but(m, &["First"]);
                // (no standing order of First's: a front would take them back, F87, and they
                // would strike as the temporary army)
                for (t, _, body) in m.tools.reads.iter_mut() {
                    if t != "hoi4_armies" {
                        continue;
                    }
                    for a in body["armies"].as_array_mut().into_iter().flatten() {
                        if a["army"] == json!("First") {
                            a["plan"] = json!([]);
                        }
                    }
                }
                m.plan["obliged"]["staging_hours"] = json!(0);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let struck: Vec<String> = m
            .state
            .oblige
            .strikers
            .iter()
            .filter(|(_, t)| **t == 4002)
            .map(|(d, _)| d.clone())
            .collect();
        let mut again = Vec::new();
        for _ in 0..5 {
            set_rows(&mut m, &|d: &mut Value| {
                if struck.contains(&text(&d["id"]).to_string()) {
                    d["province_id"] = json!(2053);
                    d["state_id"] = json!(4005);
                    d["moving_to"] = json!(2021);
                    d["in_combat"] = json!(false);
                }
            });
            let n = m.tools.acts.borrow().len();
            m.now += DAY;
            m.ticks(0, LIVE_L0D_EVERY);
            again.push(
                acts_from(&m, n)
                    .iter()
                    .filter(|(t, a)| {
                        t == "hoi4_army_move"
                            && strings(a, "divisions").iter().any(|d| struck.contains(d))
                    })
                    .count(),
            );
        }
        let stalled = m
            .outcomes()
            .iter()
            // (the strike's own finding: First's other moves, without a standing order now,
            // are watched as well and are not this claim)
            .filter(|r| {
                r["closed"] == json!("strike_stalled") && r["subject"] == json!("strike:4002")
            })
            .count();
        assert!(
            !struck.is_empty() && again.iter().sum::<usize>() == 1 && stalled == 1,
            "struck {struck:?}; again {again:?}; stalled {stalled}\n{}",
            m.acts_said()
        );
    }

    /// ITEM 3: air on the invented map: the strike on 4002 borrows a wing the plan's air
    /// section claims at a lower priority over a quiet region; an air mission whose answer's
    /// reach shows no wing in range and no base to rebase to is the no-base finding and is not
    /// posted again within the game day.
    #[test]
    fn invented_chain_air_borrowing_and_the_no_base_finding() {
        let setup = |m: &mut Moment| {
            inv_lost(m, &[4002]);
            m.plan["air_plan"] = json!([{"wing": "Wing B", "mission": "cas", "region": 9}]);
            for (t, _, body) in m.tools.reads.iter_mut() {
                if t == "hoi4_air" {
                    *body = json!({"wings": [{"wing": "Wing B", "aircraft_type": "cas_equipment_1",
                        "aircraft": 40, "region": {"id": 9}, "missions": ["cas"]}]});
                }
            }
        };
        // (the strike's air goes with its staging step, the tick after the decision)
        let (mut lent, _, _) = ticks_filled(INVENTED, &setup, 0, LIVE_L0D_EVERY);
        lent.now += LIVE_L0D_EVERY;
        lent.ticks(0, LIVE_L0D_EVERY);
        let borrowed = lent.outcomes().iter().any(|r| {
            text(&r["reason"]).contains("borrowed") && text(&r["reason"]).contains("Wing B")
        }) || lent
            .state
            .oblige
            .staged
            .get(&4002)
            .is_some_and(|s| s.borrowed.iter().any(|b| b.0 == "Wing B"));
        let (mut m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                setup(m);
                m.tools.answers.borrow_mut().insert(
                    "hoi4_air_mission".into(),
                    vec![json!({"receipt": {"status": "Verified"},
                        "reach": {"region_id": 9, "in_range": [], "out_of_range": ["Wing B"],
                            "rebase_to": [], "rebase_none": "no air base of ours in range",
                            "bases_read": 2, "nearest_bases": []}})],
                );
            },
            0,
            LIVE_L0D_EVERY,
        );
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let posted = m.tools.sent("hoi4_air_mission").len();
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let again = m.tools.sent("hoi4_air_mission").len() - posted;
        let found = m
            .outcomes()
            .iter()
            .any(|r| text(&r["effect"]).contains("cas over 4002: no base in range"));
        assert!(
            borrowed && posted >= 1 && again == 0 && found,
            "borrowed {borrowed}; posted {posted}; again {again}; found {found}\n{}",
            m.acts_said()
        );
    }

    /// ITEM 3: group addressing on the invented map: 4001, 4002 and 4003 lost as one group:
    /// each army ordered gets one front on a state of the group, one offensive on the group's
    /// deepest state and one execute (per-army fronts), and the area-defence army none.
    #[test]
    fn invented_chain_a_lost_group_is_addressed_per_army() {
        let (m, _, _) = ticks_filled(
            INVENTED,
            &|m| inv_lost(m, &[4001, 4002, 4003]),
            0,
            LIVE_L0D_EVERY,
        );
        let group = [4001, 4002, 4003];
        let mut by: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
        for (t, a) in m.tools.acts.borrow().iter() {
            let e = by.entry(text(&a["army"]).to_string()).or_default();
            let st = a["state_id"].as_i64().unwrap_or(0);
            match t.as_str() {
                "hoi4_army_front" if group.contains(&st) => e.0 += 1,
                "hoi4_army_offensive" if group.contains(&st) => e.1 += 1,
                "hoi4_army_plan" if a["execute"] == json!(true) => e.2 += 1,
                _ => {}
            }
        }
        by.retain(|_, v| *v != (0, 0, 0));
        assert!(
            !by.is_empty() && by.values().all(|v| *v == (1, 1, 1)) && !by.contains_key("Second"),
            "{by:?}\n{}",
            m.acts_said()
        );
    }

    /// ITEM 3: a lost capital first: the capital's state 4001 and 4003 are lost as two groups
    /// and only Third can give: the capital's strike gets Third's divisions; 4003 none of them.
    #[test]
    fn invented_chain_a_lost_capital_has_priority() {
        let (m, _, _) = ticks_filled(
            INVENTED,
            &|m| {
                inv_lost(m, &[4001, 4003]);
                busy_but(m, &["Third"]);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let on = |st: i64| {
            m.state
                .oblige
                .strikers
                .iter()
                .filter(|(d, t)| **t == st && d.starts_with('t'))
                .count()
        };
        assert!(
            on(4001) > 0 && on(4003) == 0,
            "capital {} plains {}\n{:?}\n{}",
            on(4001),
            on(4003),
            m.state.oblige.issued,
            m.acts_said()
        );
    }

    /// ITEM 3: sea relief on the invented map: the island 4004 is reached by no army over land
    /// and we hold its port 2042: the largest free army is moved into the port (the game ships
    /// it), the choice said "sea".
    #[test]
    fn invented_chain_an_island_is_relieved_by_sea_to_a_port_we_hold() {
        let (m, _, _) = ticks_filled(INVENTED, &|m| inv_lost(m, &[4004]), 0, LIVE_L0D_EVERY);
        let to_port = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .any(|a| a["province_id"] == json!(2042) && a["state_id"] == json!(4004));
        let said = m
            .state
            .oblige
            .issued
            .get(&4004)
            .cloned()
            .unwrap_or_default();
        assert!(to_port, "{said}\n{:?}\n{}", m.state.gave_up, m.acts_said());
    }

    /// Invented map: two victory points held by two enemies are both the enemy's, the larger
    /// first; a lost state without a victory point is aimed at its enemy provinces; an ally's
    /// province in our lost state is no target; the read has no real id anywhere.
    #[test]
    fn invented_map_victory_points_enemies_and_allies() {
        let w = invented();
        let hostile = plan_oblige::hostile_tag_list(&w["wars"]);
        assert_eq!(hostile, ["BBB", "CCC"]);
        let two = plan_oblige::retake_provinces_of(&w["states"]["4002"], "AAA", &hostile);
        assert_eq!(two, Some(vec![50021, 50022, 50023]));
        let none = plan_oblige::retake_provinces_of(&w["states"]["4003"], "AAA", &hostile);
        assert_eq!(none, Some(vec![50031, 50032]));
        let ally = plan_oblige::retake_provinces_of(&w["states"]["4006"], "AAA", &hostile);
        assert_eq!(ally, Some(vec![50062]));
        // the capital is counted like any lost state; the count per state, never per tag
        assert_eq!(plan_oblige::enemy_counted(&w["wars"], 4001), Some(4.0));
        assert_eq!(plan_oblige::enemy_counted(&w["wars"], 4002), Some(3.0));
        let by_p = plan_oblige::enemy_by_province(&w["wars"]);
        assert_eq!(by_p.values().sum::<f64>(), 5.0);
    }

    /// Invented map: a front facing two enemies keeps what both put against it; an island state
    /// is reached by no army over land (the strike is not chosen; the relief reads the ports).
    #[test]
    fn invented_map_holding_two_enemies_and_an_island() {
        let w = invented();
        let (keep, rule) =
            plan_oblige::army_keeps(&json!({}), &w["wars"], &w["supply"], "First", &[4002]);
        assert_eq!(keep, 5, "{rule}");
        assert!(rule.contains("[4010, 4011]"), "{rule}");
        let row = plan_oblige::reach_row(&w["reach_island"], 4004);
        let reach = plan_oblige::reachable(&row, &w["supply"], &HashSet::new(), &[]);
        assert!(reach.is_empty(), "{reach:?}");
        assert_eq!(list(&row, "ports")[0]["province"], json!(50059));
    }

    const L0D: &str = "live-c9r-l0d/1940.09.01.01";

    /// F41 (w20c, the 1940 save: four named moves NotApplied at 82, 84, 87 and 155 s, every
    /// division chosen in combat): with the bed's day-2 division rows (43 in combat), no move
    /// of named divisions takes one that fights or that an offensive order holds.
    #[test]
    fn f41_no_detachment_or_strike_takes_a_division_in_combat() {
        let (m, _, _) = ticks_filled(
            L0D,
            &|m: &mut Moment| {
                l0d_setup(m);
                counted(m);
                day(m, L0D, "w20c_d2");
            },
            0,
            LIVE_L0D_EVERY,
        );
        let supply = read_json(&fixture(L0D, "day/w20c_d2_supply.json"));
        let armies = read_json(&fixture(L0D, "day/w20c_d2_armies.json"));
        // test-local: in combat, or in an offensive order of the armies read
        let offs: HashSet<i64> = list(&armies, "armies")
            .iter()
            .flat_map(|a| list(a, "plan").to_vec())
            .flat_map(|p| list(&p, "offensives").to_vec())
            .filter_map(|o| o["id"].as_i64())
            .collect();
        let busy: HashSet<String> = list(&supply, "divisions")
            .iter()
            .filter(|d| {
                d["in_combat"] == json!(true)
                    || d["plan_order"].as_i64().is_some_and(|o| offs.contains(&o))
            })
            .map(|d| text(&d["id"]).to_string())
            .collect();
        let fighting = list(&supply, "divisions")
            .iter()
            .filter(|d| d["in_combat"] == json!(true))
            .count();
        let taken: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .flat_map(|a| strings(a, "divisions"))
            .filter(|d| busy.contains(d))
            .collect();
        assert!(
            fighting > 0 && taken.is_empty(),
            "{fighting} fighting; taken {taken:?}\n{}",
            m.acts_said()
        );
    }

    /// F42 (w20c: "strike on 6521 ... can give 0, committed 0" failed): no strike is sent or
    /// recorded with nothing to give; the state is held and the player woken with the holding
    /// rule's numbers (the landing bed with every army keeping its whole front).
    #[test]
    fn f42_no_operation_with_nothing_committed() {
        let (m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                day(m, W18B, "d1");
                m.plan["obliged"]["holding_share"] = json!(1.0);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let zero: Vec<String> = m
            .outcomes()
            .iter()
            .map(|r| text(&r["reason"]).to_string())
            .filter(|r| r.contains("committed 0)"))
            .collect();
        let wake = m
            .state
            .gave_up
            .iter()
            .find(|w| text(&w["reason"]).starts_with("obliged:force:763"))
            .cloned()
            .unwrap_or(Value::Null);
        assert!(
            zero.is_empty()
                // D18 (coordinator 9, 10 Dec 11:52): the hold itself is recorded, so its window
                // escalates when it ends still enemy-held; no strike is
                && m.state.oblige.attacks.get(&763).is_none_or(|a| a.kind == "hold")
                && wake["evidence"]["holding"].is_array(),
            "{zero:?}\n{wake}"
        );
    }

    /// The w20b1 landing bed for F40 (a): day 1's reads, the run's own hoi4_reach answer for
    /// 763 (its own border provinces), the bed's own province graph, staging on (the plan's
    /// default window) and two free wings (close air support, fighters).
    fn w20b1_staging() -> Moment {
        let (m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                m.plan["obliged"]["staging_hours"] = Value::Null;
                m.plan["obliged"]["size_by_battle"] = Value::Null;
                day(m, W18B, "w20b1_d1");
                let reach = read_json(&fixture(W18B, "day/w20b1_reach_763.json"));
                m.tools
                    .reads
                    .push(("hoi4_reach".into(), json!({"state_id": 763}), reach));
                m.tools.reads.push((
                    "hoi4_air".into(),
                    json!({}),
                    json!({"wings": [
                        {"wing": "Stuka 1", "aircraft_type": "cas_equipment_1", "aircraft": 50},
                        {"wing": "Jagd 1", "aircraft_type": "fighter_equipment_1", "aircraft": 80}]}),
                ));
            },
            0,
            LIVE_L0D_EVERY,
        );
        m
    }

    /// The w21 landing bed (run `run`: w21b1 or w21b2): day 1's reads, the run's own reach
    /// answer, staging on, no free wing.
    fn w21_landing(run: &str) -> Moment {
        let (m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                m.plan["obliged"]["staging_hours"] = Value::Null;
                m.plan["obliged"]["size_by_battle"] = Value::Null;
                day(m, W18B, &format!("{run}_d1"));
                // every province of state 5 at 12.9 % supply (w22ref, coordinator 9 04:45); the
                // bed's rows carry supply only for divisions in battle
                set_rows(m, &|d| {
                    if d["state_id"] == json!(5) && d["supply_percent"].is_null() {
                        d["supply_percent"] = json!(12.9);
                    }
                });
                // the w21 beds read no reach of their own: w20b1's, the same save and day
                let reach = read_json(&fixture(W18B, "day/w20b1_reach_763.json"));
                m.tools
                    .reads
                    .push(("hoi4_reach".into(), json!({"state_id": 763}), reach));
            },
            0,
            LIVE_L0D_EVERY,
        );
        m
    }

    /// The landing bed's later days: each day's reads, a tick every `LIVE_L0D_EVERY` hours up to
    /// that day (the bed's own pace), 188 lost from the first day after (as in w21b1 from H+26),
    /// 3 counted there and none on 763 from day 8 ("3.0 enemy seen" on the group).
    fn w21_days(m: &mut Moment, run: &str, days: &[(&str, GameHour)]) {
        let start = m.now;
        for (d, at) in days {
            day(m, W18B, &format!("{run}_{d}"));
            // as live: 188 lost from H+26 (5 counted), from day 8 3 there and none on 763
            if lost_of(m).iter().all(|s| *s != 188) {
                lose(m, 188, 5.0);
                for row in m.tools.states["states"]
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                {
                    if row["state_id"] == json!(188) {
                        for p in row["provinces"].as_array_mut().into_iter().flatten() {
                            p["controller"] = json!("POL");
                        }
                    }
                }
            }
            if *at >= 7 * DAY {
                set_count(m, 188, 3.0);
                set_count(m, 763, 0.0);
            }
            while m.now < start + at {
                m.now += LIVE_L0D_EVERY;
                m.ticks(0, LIVE_L0D_EVERY);
            }
        }
    }

    fn lost_of(m: &Moment) -> Vec<i64> {
        m.tools
            .reads
            .iter()
            .filter(|(t, _, _)| t == "hoi4_wars")
            .flat_map(|(_, _, b)| list(b, "occupied_own_states").to_vec())
            .filter_map(|r| r["state_id"].as_i64())
            .collect()
    }

    /// F45 (w21b1 at about day 8: a front on 763, an offensive on 188 and an execute reached
    /// Armee Nord mid-strike, all Verified; only the area defence was held): through the bed's
    /// days 1 to 9 (188 lost on day 8, the strike's window ended without 763), no army-wide order
    /// reaches Armee Nord while its strike divisions fight for 763.
    #[test]
    fn f45_no_army_wide_order_reaches_the_striking_army_through_the_window_and_a_grown_group() {
        let mut m = w21_landing("w21b1");
        let before = m.tools.acts.borrow().len();
        w21_days(
            &mut m,
            "w21b1",
            &[
                ("d3", 3 * DAY),
                ("d5", 5 * DAY),
                ("d6", 6 * DAY),
                ("d8", 8 * DAY),
                ("d9", 9 * DAY),
            ],
        );
        let wide: Vec<(String, Value)> = m.tools.acts.borrow()[before..]
            .iter()
            .filter(|(t, a)| {
                a["army"] == json!("Armee Nord")
                    && (matches!(t.as_str(), "hoi4_army_front" | "hoi4_army_offensive")
                        || (t == "hoi4_army_plan" && a["execute"] == json!(true)))
            })
            .cloned()
            .collect();
        let said: Vec<String> = m
            .outcomes()
            .iter()
            .map(|r| {
                format!(
                    "{} {}",
                    r["hour"],
                    text(&r["reason"]).chars().take(200).collect::<String>()
                )
            })
            .filter(|r| r.contains("own soil 188") || r.contains("own soil 763"))
            .collect();
        // GATES AUDIT C1 (coordinator 9, 10 Dec): absence alone passes for a quiet executor;
        // lost 188 is answered by an order that reaches the game from another army (Armee
        // Nord's strike holds 763)
        let onto_188: Vec<(String, Value)> = m.tools.acts.borrow()[before..]
            .iter()
            .filter(|(t, a)| {
                matches!(
                    t.as_str(),
                    "hoi4_army_move" | "hoi4_army_front" | "hoi4_army_offensive"
                ) && a["army"] != json!("Armee Nord")
                    && a["state_id"] == json!(188)
            })
            .cloned()
            .collect();
        assert!(
            wide.is_empty() && !onto_188.is_empty(),
            "army-wide orders to the striking army {wide:?}; orders onto 188 {onto_188:?}\n{}\n{said:#?}",
            m.acts_said()
        );
    }

    /// The staged divisions of 763 stand on its entry provinces.
    fn stand_on_entries(m: &mut Moment) {
        let s = m.state.oblige.staged[&763].clone();
        let ids: Vec<String> = s.divisions.iter().map(|(_, d)| d.clone()).collect();
        let k = std::cell::Cell::new(0usize);
        set_rows(m, &|d| {
            if ids.contains(&text(&d["id"]).to_string()) {
                d["province_id"] = json!(s.entries[k.get() % s.entries.len()]);
                d["state_id"] = json!(5);
                d["moving_to"] = Value::Null;
                k.set(k.get() + 1);
            }
        });
    }

    /// The w21 strike divisions: those the executor holds out on 763.
    fn strike_divisions(m: &Moment, target: i64) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = m
            .state
            .oblige
            .detached
            .iter()
            .filter(|(_, d)| d.1 == target)
            .map(|(id, d)| (d.0.clone(), id.clone()))
            .collect();
        v.sort();
        v
    }

    fn set_rows(m: &mut Moment, f: &dyn Fn(&mut Value)) {
        for (t, q, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_supply" && q["summary"] == json!(false) {
                for d in body["divisions"].as_array_mut().into_iter().flatten() {
                    f(d);
                }
            }
        }
    }

    /// F46 (w21b2: after 763 flipped nothing struck 188; the executor held, "4 of the divisions
    /// that can reach fight or are held by an offensive: not taken"): the sequel takes the
    /// strike's own divisions as they are: those free go onto 188's victory point in the tick
    /// 763 flips, those still fighting join when free; no new force decision, no hold.
    #[test]
    fn f46_the_sequel_takes_its_own_divisions_and_those_fighting_join_when_free() {
        let mut m = w21_landing("w21b2");
        m.state.oblige.staged.retain(|_, _| false);
        let mine = strike_divisions(&m, 763);
        assert!(!mine.is_empty(), "{}", m.acts_said());
        let busy: Vec<String> = mine.iter().take(2).map(|(_, d)| d.clone()).collect();
        // 188 lost, 763 ours again; two strike divisions still fight
        lose(&mut m, 188, 3.0);
        for row in m.tools.states["states"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if row["state_id"] == json!(188) {
                for p in row["provinces"].as_array_mut().into_iter().flatten() {
                    p["controller"] = json!("POL");
                }
            }
        }
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"] != json!(763));
                }
            }
        }
        let b = busy.clone();
        set_rows(&mut m, &|d| {
            if b.contains(&text(&d["id"]).to_string()) {
                d["in_combat"] = json!(true);
            }
        });
        let before = m.tools.sent("hoi4_army_move").len();
        m.now += DAY;
        m.ticks(0, LIVE_L0D_EVERY);
        let into: Vec<String> = m.tools.sent("hoi4_army_move")[before..]
            .iter()
            .filter(|a| a["state_id"] == json!(188))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        let free: Vec<&String> = mine
            .iter()
            .map(|(_, d)| d)
            .filter(|d| !busy.contains(d))
            .collect();
        assert!(
            free.iter().all(|d| into.contains(d)) && busy.iter().all(|d| !into.contains(d)),
            "into 188 {into:?}; free {free:?}\n{}",
            m.acts_said()
        );
        // the two are free a tick later: they join
        set_rows(&mut m, &|d| d["in_combat"] = json!(false));
        let before = m.tools.sent("hoi4_army_move").len();
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let joined: Vec<String> = m.tools.sent("hoi4_army_move")[before..]
            .iter()
            .filter(|a| a["state_id"] == json!(188))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        assert!(
            busy.iter().all(|d| joined.contains(d)),
            "joined {joined:?}\n{}",
            m.acts_said()
        );
    }

    /// F48 (w21c: seven "struck on into 61" orders with 0 divisions refused invalid_arguments
    /// when 58 flipped: each army of the offensive on 58 carried a retake expectation naming no
    /// division): the same record on the landing bed (an offensive's expectations on 763, 188
    /// lost beyond it); when 763 flips no order goes out with an empty division list (the gate's
    /// argument check refuses any) and nothing is "struck on" by an offensive's expectation.
    #[test]
    fn f48_no_order_without_divisions_when_an_offensives_state_flips() {
        let mut m = w19b_struck();
        for army in ["Armee Nord", "Armee Mitte", "Armee Süd"] {
            m.state.oblige.expects.push(plan_oblige::Expect {
                kind: "offensive".into(),
                army: army.into(),
                orders: vec![(
                    "hoi4_army_offensive".into(),
                    json!({"army": army, "state_id": 763}),
                )],
                divisions: Vec::new(),
                states: vec![763],
                line: Vec::new(),
                at: m.now,
                reissued: None,
                province: None,
                sent: Vec::new(),
                retake: true,
            });
        }
        lose(&mut m, 188, 3.0);
        for row in m.tools.states["states"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if row["state_id"] == json!(188) {
                for p in row["provinces"].as_array_mut().into_iter().flatten() {
                    p["controller"] = json!("POL");
                }
            }
        }
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"] != json!(763));
                }
            }
        }
        m.now += DAY + LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let empty: Vec<Value> = m
            .tools
            .acts
            .borrow()
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_move" && a["divisions"].as_array().is_some_and(Vec::is_empty)
            })
            .map(|(_, a)| a.clone())
            .collect();
        let by_offensive: Vec<String> = m
            .outcomes()
            .iter()
            .filter(|r| r["outcome"] == json!("struck_on"))
            .map(|r| text(&r["effect"]).to_string())
            .filter(|e| e.starts_with("0 of"))
            .collect();
        assert!(
            empty.is_empty() && by_offensive.is_empty(),
            "{empty:?}\n{by_offensive:?}"
        );
    }

    /// F41 (w21c: Armee Süd's five and Army 5's one sent again while every one fought,
    /// NotApplied at 101, 108, 120 and 157 s): through the 1940 bed's days no move names a
    /// division the division rows of that moment show in combat.
    #[test]
    fn f41_no_move_names_a_division_in_combat_through_the_1940_days() {
        let (mut m, _, _) = ticks_filled(
            L0D,
            &|m: &mut Moment| {
                l0d_setup(m);
                counted(m);
                day(m, L0D, "w21c_d2");
            },
            0,
            LIVE_L0D_EVERY,
        );
        let mut bad = Vec::new();
        for d in ["w21c_d3", "w21c_d5", "w21c_d7"] {
            day(&mut m, L0D, d);
            let fighting: HashSet<String> = list(
                &read_json(&fixture(L0D, &format!("day/{d}_supply.json"))),
                "divisions",
            )
            .iter()
            .filter(|r| r["in_combat"] == json!(true))
            .map(|r| text(&r["id"]).to_string())
            .collect();
            let before = m.tools.acts.borrow().len();
            for _ in 0..3 {
                m.now += LIVE_L0D_EVERY;
                m.ticks(0, LIVE_L0D_EVERY);
            }
            bad.extend(
                m.tools.acts.borrow()[before..]
                    .iter()
                    .filter(|(t, _)| t == "hoi4_army_move")
                    .flat_map(|(_, a)| strings(a, "divisions"))
                    .filter(|x| fighting.contains(x))
                    .map(|x| format!("{d} {x}")),
            );
        }
        assert!(bad.is_empty(), "{bad:?}");
    }

    /// F43 (coordinator 9, 04:45; the reference run w22ref: divisions crawl a province in about 40
    /// game hours at 12.9 % supply, staging never completed): staging only when it pays. On the
    /// w21b1 bed at its own supply the share would need days to stand on 6402 and 11245: the
    /// attack goes at once onto 6332 and the line says why with the numbers; at full supply the
    /// same strike stages first.
    #[test]
    fn f43_a_strike_stages_only_when_its_share_stands_there_within_a_day() {
        let low = w21_landing("w21b1");
        let onto = low
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["province_id"] == json!(6332))
            .count();
        let line: Vec<String> = low
            .outcomes()
            .iter()
            .map(|r| text(&r["reason"]).to_string())
            .filter(|r| r.contains("own soil 763: strike"))
            .collect();
        assert!(
            onto > 0
                && !low.state.oblige.staged.contains_key(&763)
                && line.iter().any(|l| l.contains("attack at once")),
            "onto 6332 {onto}; {line:?}"
        );
        let (high, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                m.plan["obliged"]["staging_hours"] = Value::Null;
                m.plan["obliged"]["size_by_battle"] = Value::Null;
                day(m, W18B, "w21b1_d1");
                let reach = read_json(&fixture(W18B, "day/w20b1_reach_763.json"));
                m.tools
                    .reads
                    .push(("hoi4_reach".into(), json!({"state_id": 763}), reach));
                set_rows(m, &|d| d["supply_percent"] = json!(100.0));
            },
            0,
            LIVE_L0D_EVERY,
        );
        assert!(
            high.state.oblige.staged.contains_key(&763),
            "{:?}",
            high.outcomes()
                .iter()
                .map(|r| text(&r["reason"]).chars().take(500).collect::<String>())
                .filter(|r| r.contains("763"))
                .collect::<Vec<_>>()
        );
    }

    /// F43 (the reference run: only 5 of ours ever engaged at 6332; the bed's supply 11-13 %):
    /// the strike says the battle's room (engaged, in reserve) and is sized by it with a reserve;
    /// its divisions under the supply a strike can succeed at are a finding and a wake naming
    /// what a player would do (retaking the state restores the supply).
    #[test]
    fn f43_the_strike_is_sized_by_the_battle_and_low_supply_is_a_finding_with_a_wake() {
        let (m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                m.plan["obliged"]["staging_hours"] = Value::Null;
                m.plan["obliged"]["size_by_battle"] = Value::Null;
                day(m, W18B, "w21b1_d1");
                set_rows(m, &|d| {
                    if d["state_id"] == json!(5) && d["supply_percent"].is_null() {
                        d["supply_percent"] = json!(12.9);
                    }
                });
                let reach = read_json(&fixture(W18B, "day/w20b1_reach_763.json"));
                m.tools
                    .reads
                    .push(("hoi4_reach".into(), json!({"state_id": 763}), reach));
                // the battle on 6332 as the reference saw it: 5 engaged
                let ids: Vec<String> = (0..5).map(|i| format!("x{i}")).collect();
                m.tools.reads.retain(|(t, _, _)| t != "hoi4_battles");
                m.tools.reads.push((
                    "hoi4_battles".into(),
                    json!({}),
                    json!({"list": [{"province": 6332, "state": 763, "our_side": "attacker",
                        "width": {"attacker_max": 105.0},
                        "attacker": {"divisions": 5, "engaged": 5, "reserve": 0,
                            "engaged_ids": ids, "reserve_ids": [],
                            "engaged_divisions": ids.iter()
                                .map(|i| json!({"id": i, "width": 20.0})).collect::<Vec<_>>()},
                        "defender": {"divisions": 4}}]}),
                ));
            },
            0,
            LIVE_L0D_EVERY,
        );
        let line: Vec<String> = m
            .outcomes()
            .iter()
            .map(|r| text(&r["reason"]).to_string())
            .filter(|r| r.contains("the battle on 6332 takes"))
            .collect();
        let wake = m
            .state
            .gave_up
            .iter()
            .find(|w| w["rule"] == json!("own_soil_strike_unready"))
            .cloned()
            .unwrap_or(Value::Null);
        assert!(
            line.iter()
                .any(|l| l.contains("takes 5 of ours (engaged 5, in reserve 0)"))
                && text(&wake["message"]).contains("retake 763"),
            "{line:?}\n{wake}"
        );
    }

    /// F44 (w21b: "no free wing flies it" over 763): a home-soil strike borrows the wings of
    /// lower priority (here a plan air entry without priority, and a wing over a quiet region),
    /// keeps them while it runs and returns them to their mission when it ends.
    #[test]
    fn f44_a_home_soil_strike_borrows_lower_priority_wings_and_returns_them() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                m.plan["obliged"]["staging_hours"] = Value::Null;
                m.plan["obliged"]["size_by_battle"] = Value::Null;
                m.plan["obliged"]["staging_pays_hours"] = json!(1000);
                m.plan["air_plan"] = json!([{"wing": "Stuka 1", "mission": "cas", "region": 7}]);
                day(m, W18B, "w21b1_d1");
                let reach = read_json(&fixture(W18B, "day/w20b1_reach_763.json"));
                m.tools
                    .reads
                    .push(("hoi4_reach".into(), json!({"state_id": 763}), reach));
                m.tools.reads.push((
                    "hoi4_air".into(),
                    json!({}),
                    json!({"wings": [
                        {"wing": "Stuka 1", "aircraft_type": "cas_equipment_1", "aircraft": 50,
                            "region": {"id": 7}, "missions": ["cas"]},
                        {"wing": "Jagd 1", "aircraft_type": "fighter_equipment_1", "aircraft": 80,
                            "region": {"id": 9}, "missions": ["air_superiority"]}]}),
                ));
            },
            0,
            LIVE_L0D_EVERY,
        );
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let lent: Vec<String> = m.state.oblige.staged.get(&763).map_or(Vec::new(), |s| {
            s.borrowed.iter().map(|b| b.0.clone()).collect()
        });
        let over: Vec<Value> = m
            .tools
            .sent("hoi4_air_mission")
            .into_iter()
            .filter(|a| a["state_id"] == json!(763))
            .collect();
        // Jagd 1 is free (no plan claims it): flown, not borrowed; Stuka 1 is borrowed
        assert!(
            lent == ["Stuka 1"] && over.len() == 2,
            "lent {lent:?}; {over:?}"
        );
        // 763 ours again, nothing beyond it: the wings go back
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"] != json!(763));
                }
            }
        }
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let back: Vec<Value> = m
            .tools
            .sent("hoi4_air_mission")
            .into_iter()
            .filter(|a| a["region"].is_string())
            .collect();
        assert!(
            back.iter()
                .any(|a| a["wing"] == json!("Stuka 1") && a["region"] == json!("7")),
            "{back:?}"
        );
    }

    /// F40 (a) (w20b1/w20b2: the divisions attacked 6332 from the border as they arrived, never
    /// more than 7 of 11 in battle, organisation 81 % to 54 %): the strike on the defended victory
    /// point stages on our provinces touching it (6402, 11245), nothing onto 6332 yet; when the
    /// staged divisions stand there the attack goes, every one of them onto 6332 in the same
    /// tick, one order per army.
    #[test]
    fn f40_a_defended_strike_stages_on_its_entry_provinces_then_attacks_all_at_once() {
        let mut m = w20b1_staging();
        let first: Vec<Value> = m.tools.sent("hoi4_army_move");
        let onto_vp = first
            .iter()
            .filter(|a| a["province_id"] == json!(6332))
            .count();
        let staged = m.state.oblige.staged.get(&763).cloned();
        let entries = staged
            .as_ref()
            .map(|s| s.entries.clone())
            .unwrap_or_default();
        let ids: Vec<String> = staged
            .as_ref()
            .map(|s| s.divisions.iter().map(|(_, d)| d.clone()).collect())
            .unwrap_or_default();
        assert!(
            onto_vp == 0
                && entries == [6402, 11245]
                && !ids.is_empty()
                && staged.as_ref().is_some_and(|s| s.until > m.now),
            "onto 6332 {onto_vp}; staged {staged:?}\n{}",
            m.acts_said()
        );
        // the staged divisions stand on the entries
        for (t, q, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_supply" && q["summary"] == json!(false) {
                for (k, d) in body["divisions"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .filter(|d| ids.contains(&text(&d["id"]).to_string()))
                    .enumerate()
                {
                    d["province_id"] = json!(entries[k % 2]);
                    d["state_id"] = json!(5);
                }
            }
        }
        let before = m.tools.sent("hoi4_army_move").len();
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let attack: Vec<Value> = m.tools.sent("hoi4_army_move")[before..]
            .iter()
            .filter(|a| a["province_id"] == json!(6332))
            .cloned()
            .collect();
        let mut onto: Vec<String> = attack
            .iter()
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        onto.sort();
        let mut want = ids.clone();
        want.sort();
        let armies: HashSet<String> = attack
            .iter()
            .map(|a| text(&a["army"]).to_string())
            .collect();
        assert!(
            onto == want && armies.len() == attack.len(),
            "attack {attack:?}\nstaged {want:?}\n{}",
            m.acts_said()
        );
    }

    /// F40 (a) width: when a recount leaves more staged than the need, those beyond it go onto
    /// the state's other enemy-held provinces beside 6332 touching our ground, not onto 6332.
    #[test]
    fn f40_a_force_beyond_the_need_takes_the_secondary_province() {
        let mut m = w20b1_staging();
        let s = m.state.oblige.staged.get(&763).cloned().unwrap();
        // beside 6332 and touching our ground on day 1: 395 (266, 9398, 11245) and 11265 (3288)
        assert_eq!(s.secondary, [395, 11265], "{s:?}");
        lose(&mut m, 763, 2.0);
        stand_on_entries(&mut m);
        let before = m.tools.sent("hoi4_army_move").len();
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let after: Vec<Value> = m.tools.sent("hoi4_army_move")[before..].to_vec();
        let on = |p: i64| -> usize {
            after
                .iter()
                .filter(|a| a["province_id"] == json!(p))
                .map(|a| strings(a, "divisions").len())
                .sum()
        };
        let need = plan_oblige::force_needed(&m.plan, 2.0, 0).ceil() as usize;
        assert!(
            on(6332) == need && on(395) + on(11265) == s.divisions.len() - need && on(395) > 0,
            "6332 {} 395 {} need {need} staged {}\n{}",
            on(6332),
            on(395),
            s.divisions.len(),
            m.acts_said()
        );
    }

    /// F40 (a) air: close air support and superiority are asked over the target at the staging;
    /// a mission out of range is rebased where the refusal's reach block says a base covers it,
    /// then asked again; each answer is a row.
    #[test]
    fn f40_a_the_strike_asks_for_air_and_rebases_a_wing_out_of_range() {
        let far = crate::answer_shapes::sample("hoi4_air_mission.region_out_of_range").unwrap();
        let e = &far["error"];
        let mut reach = e["data"].clone();
        for b in reach["rebase_to"].as_array_mut().into_iter().flatten() {
            b["covers"] = json!(["Stuka 1"]);
        }
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                m.plan["obliged"]["staging_hours"] = Value::Null;
                m.plan["obliged"]["size_by_battle"] = Value::Null;
                day(m, W18B, "w20b1_d1");
                let r = read_json(&fixture(W18B, "day/w20b1_reach_763.json"));
                m.tools
                    .reads
                    .push(("hoi4_reach".into(), json!({"state_id": 763}), r));
                m.tools.reads.push((
                    "hoi4_air".into(),
                    json!({}),
                    json!({"wings": [
                        {"wing": "Stuka 1", "aircraft_type": "cas_equipment_1", "aircraft": 50},
                        {"wing": "Jagd 1", "aircraft_type": "fighter_equipment_1", "aircraft": 80}]}),
                ));
                m.tools.refuse.borrow_mut().insert(
                    "hoi4_air_mission".into(),
                    vec![Error::new("region_out_of_range", "out of range")
                        .with_data(reach.clone())],
                );
            },
            0,
            LIVE_L0D_EVERY,
        );
        // the staging's first watch asks for air
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let missions = m.tools.sent("hoi4_air_mission");
        let rebase = m.tools.sent("hoi4_air_rebase");
        let rows: Vec<String> = m
            .outcomes()
            .iter()
            .filter(|r| text(&r["subject"]) == "strike:763")
            .map(|r| text(&r["effect"]).to_string())
            .collect();
        assert!(
            missions.len() == 3
                && missions.iter().all(|a| a["state_id"] == json!(763))
                && rebase.len() == 1
                && strings(&rebase[0], "wings") == ["Stuka 1"]
                && rows.iter().any(|r| r.contains("region_out_of_range"))
                && rows.iter().any(|r| r.contains("air_superiority")),
            "missions {missions:?}; rebase {rebase:?}; rows {rows:?}"
        );
    }

    /// F44 (bridge 61c3354c; w21: "rebase_to [] over 188", nothing said why): a mission no base
    /// can bring in range is a finding row naming the refusal's reason (rebase_none, the bases
    /// read, the full bases in range, the nearest bases and the wings' ranges).
    #[test]
    fn f44_an_air_mission_no_base_brings_in_range_says_why_in_its_finding() {
        let far = crate::answer_shapes::sample("hoi4_air_mission.region_out_of_range").unwrap();
        let mut reach = far["error"]["data"].clone();
        let full = reach["rebase_to"].clone();
        reach["rebase_to"] = json!([]);
        reach["rebase_full"] = full;
        reach["rebase_none"] = json!("bases_in_range_full");
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                m.plan["obliged"]["staging_hours"] = Value::Null;
                m.plan["obliged"]["size_by_battle"] = Value::Null;
                day(m, W18B, "w20b1_d1");
                let r = read_json(&fixture(W18B, "day/w20b1_reach_763.json"));
                m.tools
                    .reads
                    .push(("hoi4_reach".into(), json!({"state_id": 763}), r));
                m.tools.reads.push((
                    "hoi4_air".into(),
                    json!({}),
                    json!({"wings": [
                        {"wing": "Stuka 1", "aircraft_type": "cas_equipment_1", "aircraft": 50}]}),
                ));
                m.tools.refuse.borrow_mut().insert(
                    "hoi4_air_mission".into(),
                    vec![Error::new("region_out_of_range", "out of range")
                        .with_data(reach.clone())],
                );
            },
            0,
            LIVE_L0D_EVERY,
        );
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let rows: Vec<String> = m
            .outcomes()
            .iter()
            .filter(|r| text(&r["subject"]) == "strike:763")
            .map(|r| text(&r["effect"]).to_string())
            .filter(|r| r.contains("no base covers it"))
            .collect();
        assert!(
            !rows.is_empty()
                && rows
                    .iter()
                    .all(|r| r.contains("rebase_none bases_in_range_full")
                        && r.contains("in range but full: state")
                        && r.contains("km")),
            "{rows:?}"
        );
    }

    /// F52 (w24e1/e2: air superiority over the target refused events_open at the first tick,
    /// never asked again): a transient refusal is asked again on the next tick, once.
    #[test]
    fn f52_a_transient_air_refusal_is_asked_again_once_on_the_next_tick() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                m.plan["obliged"]["staging_hours"] = Value::Null;
                m.plan["obliged"]["size_by_battle"] = Value::Null;
                day(m, W18B, "w20b1_d1");
                let r = read_json(&fixture(W18B, "day/w20b1_reach_763.json"));
                m.tools
                    .reads
                    .push(("hoi4_reach".into(), json!({"state_id": 763}), r));
                m.tools.reads.push((
                    "hoi4_air".into(),
                    json!({}),
                    json!({"wings": [
                        {"wing": "Jagd 1", "aircraft_type": "fighter_equipment_1", "aircraft": 80}]}),
                ));
                m.tools.refuse.borrow_mut().insert(
                    "hoi4_air_mission".into(),
                    (0..4)
                        .map(|_| Error::new("events_open", "an event window is open: events_open"))
                        .collect(),
                );
            },
            0,
            LIVE_L0D_EVERY,
        );
        for _ in 0..4 {
            m.now += LIVE_L0D_EVERY;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        let asks = m
            .tools
            .sent("hoi4_air_mission")
            .iter()
            .filter(|a| a["mission"] == json!("air_superiority"))
            .count();
        assert_eq!(asks, 2, "{}", m.acts_said());
    }

    /// F40 (a) battle count: after the attack, once a game day, a row says how many strike
    /// divisions fight on 6332 (hoi4_battles engaged_ids and reserve_ids) against the defenders
    /// seen; fewer than staged for a day is a finding.
    #[test]
    fn f40_a_fewer_in_battle_than_staged_for_a_day_is_a_finding() {
        let mut m = w20b1_staging();
        let ids: Vec<String> = m.state.oblige.staged[&763]
            .divisions
            .iter()
            .map(|(_, d)| d.clone())
            .collect();
        stand_on_entries(&mut m);
        m.now += LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        m.tools.reads.retain(|(t, _, _)| t != "hoi4_battles");
        m.tools.reads.push((
            "hoi4_battles".into(),
            json!({}),
            json!({"list": [{"province": 6332, "state": 763, "our_side": "attacker",
                "attacker": {"divisions": 3, "engaged_ids": &ids[..2], "reserve_ids": &ids[2..3]},
                "defender": {"divisions": 4, "engaged_ids": ["x"], "reserve_ids": []}}]}),
        ));
        for _ in 0..3 {
            m.now += 13;
            m.ticks(0, LIVE_L0D_EVERY);
        }
        let rows: Vec<Value> = m
            .outcomes()
            .into_iter()
            .filter(|r| text(&r["subject"]) == "strike:763")
            .collect();
        let counted = rows.iter().any(|r| {
            text(&r["effect"]).starts_with(&format!(
                "3 of {} strike divisions in battle on 6332 against 4",
                ids.len()
            ))
        });
        let finding = rows
            .iter()
            .any(|r| text(&r["effect"]).starts_with("fewer in battle than staged"));
        assert!(counted && finding, "{rows:?}");
    }

    /// F40 (b) THE SEQUEL (w20b1/w20b2: 188 was reached only through 763; 763 flipped at H+239
    /// and H+252 and nothing took 188): when 763 is ours again, the strike's divisions are sent
    /// on into 188, onto its victory point, at once, and the operation is recorded there.
    #[test]
    fn f40_the_strike_strikes_on_into_the_state_beyond_when_its_target_flips() {
        let mut m = w19b_struck();
        let struck: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["state_id"] == json!(763))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        lose(&mut m, 188, 3.0);
        for row in m.tools.states["states"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if row["state_id"] == json!(188) {
                for p in row["provinces"].as_array_mut().into_iter().flatten() {
                    p["controller"] = json!("POL");
                }
            }
        }
        // 763 is ours again
        for (t, _, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_wars" {
                if let Some(rows) = body["occupied_own_states"].as_array_mut() {
                    rows.retain(|r| r["state_id"] != json!(763));
                }
            }
        }
        // the battle for 763 is over
        set_rows(&mut m, &|d| d["in_combat"] = json!(false));
        m.now += DAY + LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let on: Vec<Value> = m
            .tools
            .sent("hoi4_army_move")
            .into_iter()
            .filter(|a| {
                a["state_id"] == json!(188)
                    && a["divisions"].as_array().is_some_and(|d| d.len() > 1)
            })
            .collect();
        let same = on.iter().any(|a| {
            let mut d = strings(a, "divisions");
            let mut w = struck.clone();
            d.sort();
            w.sort();
            d == w
        });
        let op = m
            .state
            .oblige
            .attacks
            .get(&188)
            .map(|a| (a.kind.clone(), a.ours));
        assert!(
            same && op == Some(("strike".to_string(), struck.len() as f64)),
            "moves into 188 {on:?}; operation {op:?}\n{}",
            m.acts_said()
        );
    }

    /// F40 (b) (w20b: at day 7.2, the strike on 763 still running, a front on 763, an
    /// offensive on 188 and an execute went to Armee Nord): the guard refuses every army-wide
    /// order to an army whose divisions strike, whoever sends it. (F87: Armee Nord's front
    /// would walk them home, so its strike goes as the temporary army: that army is the one
    /// whose divisions strike.)
    #[test]
    fn f40_no_army_wide_order_reaches_an_army_whose_divisions_strike() {
        let mut m = w19b_struck();
        let army = m
            .state
            .oblige
            .detached
            .values()
            .find(|d| d.2.contains(&763))
            .map(|d| d.0.clone())
            .unwrap_or_else(|| "Armee Nord".into());
        let before = m.tools.acts.borrow().len();
        for (tool, args) in [
            ("hoi4_army_front", json!({"army": army, "state_id": 763})),
            (
                "hoi4_army_offensive",
                json!({"army": army, "state_id": 188}),
            ),
            ("hoi4_army_plan", json!({"army": army, "execute": true})),
        ] {
            let (ok, why) = m.state.act(&m.tools, "lease", tool, args, "of").unwrap();
            assert!(
                !ok && why.contains("detachment_in_force"),
                "{tool}: {ok} {why}"
            );
        }
        assert_eq!(m.tools.acts.borrow().len(), before);
    }

    /// F38 (a) (w19b I0005 at H+22: "strike on 6332 (9.0 enemy counted, 18 needed; ...
    /// committed 12) (default): " failed with nothing after it): the enemy counted fell from 10
    /// to 9 and the strike was decided again; nothing was left to give and the failure carried
    /// no reason. A strike runs on while the enemy does not grow, and no own-soil outcome is
    /// ever a failure without its cause.
    #[test]
    fn f38_a_strike_runs_on_when_the_count_falls_and_no_failure_is_empty() {
        let mut m = w19b_struck();
        // the strike's moves (188's own detachment is another decision: with the screen of
        // state 5 kept it comes from Panzergruppe Nord a tick later)
        let into_763 = |m: &Moment| {
            m.tools
                .sent("hoi4_army_move")
                .iter()
                .filter(|a| a["state_id"] == json!(763))
                .count()
        };
        let first = into_763(&m);
        set_count(&mut m, 763, 9.0);
        m.now += 22;
        m.ticks(0, LIVE_L0D_EVERY);
        let empty: Vec<String> = m
            .outcomes()
            .iter()
            .map(|r| text(&r["reason"]).to_string())
            .filter(|r| r.starts_with("attempted, failed") && r.trim_end().ends_with(':'))
            .collect();
        let running = m
            .state
            .oblige
            .attacks
            .get(&763)
            .is_some_and(|a| a.kind == "strike" && a.running());
        assert!(
            empty.is_empty() && running && into_763(&m) == first,
            "empty failures {empty:?}; strike running {running}\n{}",
            m.acts_said()
        );
    }

    /// F38 (b) (w19b: 188 fell at H+36; at day 1.5 the group [763, 188] got a front on 763, an
    /// offensive on 188 and a plan for Armee Nord, and the 12 strike divisions went into plan
    /// orders 71 and 73 and stood on the border of state 5 until day 6): a running strike is
    /// never overridden: no army-wide order for the army whose divisions strike, its strike
    /// divisions stay detached, and 188 is struck on its own by divisions in no strike, or held
    /// with a wake when none can be given (F40 b: 188 is reached only through 763).
    #[test]
    fn f38_a_running_strike_is_never_overridden_when_the_group_grows() {
        let mut m = w19b_struck();
        let struck: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["state_id"] == json!(763))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        let before = m.tools.acts.borrow().len();
        // as at H+36 live: 188 lost, 5 counted on the group (none left counted on 763)
        lose(&mut m, 188, 5.0);
        set_count(&mut m, 763, 0.0);
        for row in m.tools.states["states"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            if row["state_id"] == json!(188) {
                for p in row["provinces"].as_array_mut().into_iter().flatten() {
                    p["controller"] = json!("POL");
                }
            }
        }
        m.now += 36;
        m.ticks(0, LIVE_L0D_EVERY);
        m.now += 12;
        m.ticks(0, LIVE_L0D_EVERY);
        let later: Vec<(String, Value)> = m.tools.acts.borrow()[before..].to_vec();
        let army_wide: Vec<&(String, Value)> = later
            .iter()
            .filter(|(t, a)| {
                matches!(
                    t.as_str(),
                    "hoi4_army_front" | "hoi4_army_offensive" | "hoi4_army_plan"
                ) && a["army"] == json!("Armee Nord")
            })
            .collect();
        let reused: Vec<String> = later
            .iter()
            .filter(|(t, a)| t == "hoi4_army_move" && a["state_id"] == json!(188))
            .flat_map(|(_, a)| strings(a, "divisions"))
            .filter(|d| struck.contains(d))
            .collect();
        let kept = struck
            .iter()
            .filter(|d| m.state.oblige.detached.contains_key(d.as_str()))
            .count();
        let on_188: Vec<&(String, Value)> = later
            .iter()
            .filter(|(t, a)| {
                t == "hoi4_army_move" && a["state_id"] == json!(188) && a["province_id"].is_i64()
            })
            .collect();
        let woke = m
            .state
            .gave_up
            .iter()
            .any(|w| text(&w["reason"]).starts_with("obliged:force:188"));
        assert!(
            !struck.is_empty()
                && army_wide.is_empty()
                && reused.is_empty()
                && kept == struck.len()
                // F40 (b): 188 is reached only through 763: it is held, the player woken
                && woke,
            "army-wide {army_wide:?}; strike divisions sent to 188 {reused:?}; detached {kept} of {}; \
             strike on 188 {on_188:?}; force wake {woke}\n{}",
            struck.len(),
            m.acts_said()
        );
    }

    /// F39 (w19b: not one effect row of the strike beyond "the effect shows 36 game hours after
    /// the order", judged by position): the strike's check reads the division rows hoi4_supply
    /// gives (`moving_to`, `in_combat`, the server's shape) and writes what it reads: a day
    /// after the order its divisions march onto 6332 or fight, an effect_running row with those
    /// counts, no re-send.
    #[test]
    fn f39_a_strike_writes_effect_rows_from_the_division_rows() {
        let mut m = w19b_struck();
        let ids: Vec<String> = m
            .tools
            .sent("hoi4_army_move")
            .iter()
            .filter(|a| a["state_id"] == json!(763))
            .flat_map(|a| strings(a, "divisions"))
            .collect();
        let to_763 = |m: &Moment| {
            m.tools
                .sent("hoi4_army_move")
                .iter()
                .filter(|a| a["state_id"] == json!(763))
                .count()
        };
        let first = to_763(&m);
        for (t, a, body) in m.tools.reads.iter_mut() {
            if t != "hoi4_supply" || a["summary"] != json!(false) {
                continue;
            }
            for (i, d) in body["divisions"]
                .as_array_mut()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if ids.iter().any(|x| d["id"] == json!(x)) {
                    d["moving_to"] = json!(6332);
                    d["in_combat"] = json!(i % 3 == 0);
                }
            }
        }
        m.now += DAY + LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        let rows: Vec<Value> = m
            .outcomes()
            .into_iter()
            .filter(|r| {
                text(&r["id"]).starts_with("effect:") && text(&r["subject"]).ends_with(":763")
            })
            .collect();
        let running = rows.iter().any(|r| {
            r["closed"] == json!("effect_running")
                && r["read"]["moving_to"].as_u64().unwrap_or(0) > 0
                && r["read"]["provinces"] == json!([6332])
        });
        assert!(
            running && to_763(&m) == first,
            "rows {rows:?}\n{}",
            m.acts_said()
        );
    }

    /// F36 (also): an offensive's effect is contact: its divisions in or bordering the target
    /// group, else effect_absent (w18b: "executing" with 0 divisions in 763, and no absent row
    /// until the window's end). An army read that failed (F37: capability_unavailable at d3 and
    /// d6) is no effect seen either.
    #[test]
    fn f36_an_offensive_without_divisions_in_contact_has_no_effect() {
        let (mut m, _, _) = ticks_filled(
            W18B,
            &|m: &mut Moment| {
                w18_setup(m);
                day(m, W18B, "d1");
                // a broad group (763 and 188): front and offensive by state
                lose(m, 188, 1.0);
                m.plan["obliged"]["attack_ratio"] = json!(0.05);
            },
            0,
            LIVE_L0D_EVERY,
        );
        let attackers = attacking_armies(&m.tools.acts.borrow());
        assert!(!attackers.is_empty(), "no offensive: {}", m.acts_said());
        // the bed's line: every division of the attackers off the contact (a province of the
        // army's state that borders no province of 763)
        let graph = m
            .tools
            .reads
            .iter()
            .find(|(t, _, _)| t == "hoi4_province_graph")
            .map(|r| r.2.clone())
            .unwrap();
        let contact = contact_of(&graph, &[763]);
        let off = list(&graph, "provinces")
            .iter()
            .filter(|p| p["state_id"] == json!(5))
            .filter_map(|p| p["province"].as_i64())
            .find(|p| !contact.contains(p))
            .unwrap();
        for (t, a, body) in m.tools.reads.iter_mut() {
            if t == "hoi4_supply" && a["summary"] == json!(false) {
                for d in body["divisions"].as_array_mut().into_iter().flatten() {
                    if attackers.contains(&text(&d["army"]).to_string()) {
                        d["province_id"] = json!(off);
                        d["state_id"] = json!(5);
                    }
                }
            }
        }
        // first window: the army read failed (F37)
        let armies = m
            .tools
            .reads
            .iter()
            .position(|(t, _, _)| t == "hoi4_armies")
            .unwrap();
        let kept = m.tools.reads.remove(armies);
        m.tools.reads.push((
            "hoi4_armies".into(),
            json!({}),
            json!({"code": "capability_unavailable"}),
        ));
        m.now += DAY + LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        // second window: the army read, its divisions off the contact
        m.tools.reads.retain(|(t, _, _)| t != "hoi4_armies");
        m.tools.reads.push(kept);
        m.now += DAY + LIVE_L0D_EVERY;
        m.ticks(0, LIVE_L0D_EVERY);
        // (the group's lead state names the subject: 188 or 763)
        let rows: Vec<Value> = [188, 763]
            .iter()
            .flat_map(|s| effect_rows(&m, &format!("{}:{s}", attackers[0])))
            .collect();
        assert!(
            rows.iter().any(|r| r["closed"] == json!("effect_absent"))
                && rows.iter().any(|r| r["closed"] == json!("escalated"))
                && !rows.iter().any(|r| r["closed"] == json!("effect_seen")),
            "{rows:#?}"
        );
    }
}
