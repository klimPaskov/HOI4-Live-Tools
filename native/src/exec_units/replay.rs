//! REPLAY OF A RECORDED WAR, OPEN LOOP: the real units lane run over every hour of a recorded war
//! in seconds, its orders through the core's own gate, and per game day what it would order,
//! which rule held or stopped what, the divisions with an attack, the divisions without a task,
//! the borders left empty and the orders refused.
//!
//! What open loop cannot show: the world does not react. Every hour's picture is the recorded
//! game's read (the build that played it), not the result of the orders this build would give; an
//! order answered "applied" here changed nothing in the next read. The attack the read shows is
//! the recorded build's; the lane's own attack is the order it gives. A replay therefore finds the
//! decision chain's defects (an order never given, a hold without a reason or an end, a border
//! nobody names), never the outcome of a war.
//!
//! A recording is one JSON document (the war-bed format, `Recording::from_bed`): `reads` (each
//! `{hour, armies, wars: <index into wars>}`, optional `battles` and `divisions`), `wars`
//! (distinct bodies), `states` (the target's states read), optional `graph`, `own_states`,
//! `reads_on_ask`, `plan`, `verdicts` (the live answers by order tool and army), `lacks` (what the
//! recording does not hold). The battery's `raw_reads.jsonl` converts to it
//! (`Recording::from_raw_reads`).

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

use super::core_draft::{extra_key, Order, Outcome, OutcomeResult, Picture, DAY};
use super::directives::hour_of_date;
use super::lane::UnitsLane;

/// One recorded read moment: the armies and wars bodies, optional battles and per-division rows.
#[derive(Clone, Debug)]
pub struct Read {
    pub hour: i64,
    pub armies: Value,
    pub wars: usize,
    pub battles: Option<Value>,
    pub divisions: Option<Value>,
}

/// A recorded war: the lane's inputs as far as the recording holds them.
#[derive(Clone, Debug, Default)]
pub struct Recording {
    pub name: String,
    pub player: String,
    pub reads: Vec<Read>,
    pub wars: Vec<Value>,
    pub plan: Value,
    /// the target's states read (answered when the lane asks for its owner)
    pub states: Option<Value>,
    pub own_states: Option<Value>,
    pub graph: Option<Value>,
    /// the states read is in the picture only in an hour the lane asks for it, as live
    pub on_ask: bool,
    /// the live answers by "tool army" (refusal code; absent = applied)
    pub verdicts: BTreeMap<String, String>,
    /// what the recording does not hold (each an input the replay cannot give the lane)
    pub lacks: Vec<String>,
}

/// The game hour of a date "Y.M.D.H".
pub fn hour_of(date: &str) -> Option<i64> {
    let h = date
        .split('.')
        .nth(3)
        .and_then(|x| x.trim().parse::<i64>().ok())
        .unwrap_or(0);
    hour_of_date(date).map(|d| d + h)
}

impl Recording {
    /// A war bed (the fixtures' format): `bed` is one entry of a fixture's `beds`.
    pub fn from_bed(name: &str, bed: &Value) -> Recording {
        let reads = bed["reads"].as_array().into_iter().flatten().map(|r| Read {
            hour: r["hour"].as_i64().unwrap_or(0),
            armies: r["armies"].clone(),
            wars: r["wars"].as_u64().unwrap_or(0) as usize,
            battles: r.get("battles").cloned(),
            divisions: r.get("divisions").cloned(),
        });
        let player = bed["player"]
            .as_str()
            .or_else(|| bed["wars"][0]["player"].as_str())
            .unwrap_or("GER")
            .to_string();
        let mut lacks: Vec<String> = bed["lacks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(String::from))
            .collect();
        if lacks.is_empty() {
            for (k, what) in [
                ("graph", "province graph"),
                ("own_states", "own states read"),
                (
                    "divisions",
                    "per-division rows (strength, organisation, supply)",
                ),
                ("battles", "battles read"),
                ("templates", "templates"),
                ("enemy", "enemy estimate inputs"),
                ("memory", "lane memory at war start"),
                ("verdicts", "the live order verdicts"),
            ] {
                let held = bed.get(k).is_some()
                    || bed["reads"]
                        .as_array()
                        .is_some_and(|r| r.iter().any(|x| x.get(k).is_some()));
                if !held {
                    lacks.push(what.to_string());
                }
            }
        }
        Recording {
            name: name.to_string(),
            player,
            reads: reads.collect(),
            wars: bed["wars"].as_array().cloned().unwrap_or_default(),
            plan: bed["plan"].clone(),
            states: bed.get("states").cloned(),
            own_states: bed.get("own_states").cloned(),
            graph: bed.get("graph").cloned(),
            on_ask: bed["reads_on_ask"].as_bool().unwrap_or(false),
            verdicts: bed["verdicts"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect(),
            lacks,
        }
    }

    /// The battery's `raw_reads.jsonl` (one line per read: tool, date, body): every armies read
    /// with the latest wars and battles read beside it. `plan` is the run's plan (its cut).
    pub fn from_raw_reads(name: &str, jsonl: &str, plan: Value) -> Recording {
        let mut rec = Recording {
            name: name.to_string(),
            plan,
            ..Default::default()
        };
        let mut wars: Option<Value> = None;
        let mut battles: Option<Value> = None;
        for line in jsonl.lines() {
            let Ok(row) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(hour) = row["date"].as_str().and_then(hour_of) else {
                continue;
            };
            match row["tool"].as_str() {
                Some("hoi4_wars") => {
                    if rec.player.is_empty() {
                        rec.player = row["body"]["player"].as_str().unwrap_or("").to_string();
                    }
                    wars = Some(row["body"].clone());
                }
                Some("hoi4_battles") => battles = Some(row["body"].clone()),
                Some("hoi4_armies") => {
                    let Some(w) = wars.clone() else { continue };
                    let idx = match rec.wars.iter().position(|x| *x == w) {
                        Some(i) => i,
                        None => {
                            rec.wars.push(w);
                            rec.wars.len() - 1
                        }
                    };
                    if rec.reads.last().is_some_and(|r| r.hour >= hour) {
                        continue;
                    }
                    rec.reads.push(Read {
                        hour,
                        armies: row["body"].clone(),
                        wars: idx,
                        battles: battles.take(),
                        divisions: None,
                    });
                }
                _ => {}
            }
        }
        rec.on_ask = true;
        rec.lacks = [
            "province graph",
            "own states read",
            "the target's states read",
            "per-division rows (strength, organisation, supply)",
            "templates",
            "enemy estimate inputs",
            "lane memory at war start",
            "the live order verdicts",
            "reads between the recorded moments (about one a game day)",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        rec
    }

    /// The picture of one hour from a read (per-division rows from the read's own when recorded,
    /// else drawn from the armies read at full strength, organisation and supply: an assumption
    /// the recording's `lacks` names).
    pub fn picture(&self, hour: i64, read: &Read) -> Picture {
        let divisions = read
            .divisions
            .clone()
            .unwrap_or_else(|| json!({"divisions": division_rows(&read.armies)}));
        let wars = self
            .wars
            .get(read.wars)
            .cloned()
            .unwrap_or_else(|| json!({}));
        let mut sections: Vec<(&'static str, Value)> = vec![
            ("clock", json!({"player": self.player})),
            ("armies", read.armies.clone()),
            ("wars", wars),
            ("divisions", divisions),
        ];
        if let Some(b) = &read.battles {
            sections.push(("battles", b.clone()));
        }
        let mut extra: Vec<(&str, Value, Value)> = Vec::new();
        if !self.on_ask {
            if let (Some(s), Some(owner)) = (&self.states, self.states_owner()) {
                extra.push(("hoi4_states", json!({"query": owner}), s.clone()));
            }
        }
        Picture::from_bodies(hour, &sections, &extra)
    }

    fn states_owner(&self) -> Option<String> {
        self.states.as_ref()?["states"].as_array()?.first()?["owner"]
            .as_str()
            .map(String::from)
    }

    /// The lane's own extra reads of this hour answered from the recording, as the loop answers
    /// them live; any other read stays unanswered (the lane sees it UNKNOWN).
    fn answer_asked(&self, lane: &UnitsLane, pic: &mut Picture) {
        let owner = self.states_owner().unwrap_or_default();
        for (tool, args) in lane.extra_reads(pic) {
            let body = match tool.as_str() {
                "hoi4_states" if args["owned_only"].as_bool() == Some(true) => {
                    self.own_states.clone()
                }
                "hoi4_states" if args["query"].as_str() == Some(owner.as_str()) => {
                    self.states.clone()
                }
                "hoi4_province_graph" => self.graph.clone(),
                _ => None,
            };
            if let Some(b) = body {
                pic.extra
                    .insert(extra_key(&tool, &args), std::sync::Arc::new(b));
            }
        }
    }
}

/// Per-division rows from an armies read (the state each stands in), full strength.
fn division_rows(armies: &Value) -> Vec<Value> {
    let mut rows = Vec::new();
    let row = |id: &Value, army: Value, st: Value| json!({"id": id, "army": army, "state": st, "strength": 1.0, "organisation_ratio": 1.0, "supply_percent": 100.0, "supply_ratio": 1.0});
    for a in armies["armies"].as_array().into_iter().flatten() {
        let mut ids = a["divisions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter();
        for (st, n) in a["states"].as_object().into_iter().flatten() {
            for _ in 0..n.as_u64().unwrap_or(0) {
                if let Some(id) = ids.next() {
                    rows.push(row(
                        &id,
                        a["army"].clone(),
                        json!(st.parse::<u64>().unwrap_or(0)),
                    ));
                }
            }
        }
    }
    for u in armies["unassigned_by_state"]
        .as_array()
        .into_iter()
        .flatten()
    {
        for id in u["division_ids"].as_array().into_iter().flatten() {
            rows.push(row(id, Value::Null, u["state_id"].clone()));
        }
    }
    rows
}

/// One order of the replay and its verdict.
#[derive(Clone, Debug, PartialEq)]
pub struct Sent {
    pub hour: i64,
    pub tool: String,
    pub args: Value,
    pub object: String,
    /// "applied", or the refusal (the core gate's rule, the emit guard's, the live verdict)
    pub verdict: String,
}

impl Sent {
    pub fn army(&self) -> Option<&str> {
        self.args["army"].as_str()
    }
    /// An order that sends divisions into an attack (an offensive drawn, a plan executed).
    pub fn attacks(&self) -> bool {
        self.tool == "hoi4_army_offensive"
            || (self.tool == "hoi4_army_plan" && self.args["execute"].as_bool() == Some(true))
    }
}

/// The replay of one recording: every order with its verdict and every record, by hour.
#[derive(Clone, Debug, Default)]
pub struct Replay {
    pub name: String,
    pub hours: usize,
    pub sent: Vec<Sent>,
    pub records: Vec<Value>,
    pub ms: f64,
}

/// Run the lane over every hour of the recording (each read stands until the next one's hour),
/// every order through the core's gate (same-cause and undo rules on the core's ledger), answered
/// by the recording's live verdicts where it holds them, else applied.
pub fn run(rec: &Recording) -> Replay {
    use crate::exec_core::Result_;
    let t0 = std::time::Instant::now();
    let mut lane = UnitsLane::default();
    let mut core = crate::exec_rules::Ledger::default();
    let rules: Vec<Box<dyn crate::exec_rules::Rule>> = vec![
        Box::new(crate::exec_rules::UnchangedCause),
        Box::new(crate::exec_rules::UndoPair),
    ];
    let mut outcomes: Vec<Outcome> = Vec::new();
    let mut out = Replay {
        name: rec.name.clone(),
        ..Default::default()
    };
    for (i, read) in rec.reads.iter().enumerate() {
        let to = rec
            .reads
            .get(i + 1)
            .map_or(read.hour + 24, |r| r.hour)
            .max(read.hour + 1);
        for hour in read.hour..to {
            let mut pic = rec.picture(hour, read);
            if rec.on_ask {
                rec.answer_asked(&lane, &mut pic);
            } else if i == 0 && hour == read.hour {
                if let Some(g) = &rec.graph {
                    pic.extra.insert(
                        extra_key("hoi4_province_graph", &json!({"states": []})),
                        std::sync::Arc::new(g.clone()),
                    );
                }
                if let Some(o) = &rec.own_states {
                    pic.extra.insert(
                        extra_key(
                            "hoi4_states",
                            &json!({"query": rec.player, "owned_only": true}),
                        ),
                        std::sync::Arc::new(o.clone()),
                    );
                }
            }
            let r = lane.decide(&pic, &rec.plan, &outcomes);
            outcomes.clear();
            out.hours += 1;
            let cpic = crate::exec_core::Picture {
                hour,
                ..Default::default()
            };
            for o in &r.orders {
                let c = super::core_lane::order(o);
                let (_, refused) =
                    crate::exec_rules::check_all(vec![c.clone()], &cpic, &core, &rules);
                let mut sent = Sent {
                    hour,
                    tool: o.tool.clone(),
                    args: o.args.clone(),
                    object: o.objects.first().cloned().unwrap_or_default(),
                    verdict: "applied".into(),
                };
                if let Some((_, why)) = refused.first() {
                    let name = why
                        .split_once(": ")
                        .map_or(why.as_str(), |x| x.0)
                        .to_string();
                    sent.verdict = format!("gate:{name}");
                    out.sent.push(sent);
                    outcomes.push(Outcome {
                        id: o.id.clone(),
                        result: OutcomeResult::Refused(name),
                    });
                    continue;
                }
                let res = match verdict(rec, o) {
                    Some(code) if code.starts_with("stale_at_post") => Result_::Diverged(code),
                    Some(code) => Result_::Refused(code),
                    None => Result_::Applied,
                };
                core.record(
                    &c,
                    &crate::exec_core::Outcome {
                        id: o.id.clone(),
                        lane: c.lane,
                        tool: o.tool.clone(),
                        hour,
                        result: res.clone(),
                    },
                );
                let (v, result) = match res {
                    Result_::Refused(code) => (code.clone(), OutcomeResult::Refused(code)),
                    Result_::Diverged(code) => (code.clone(), OutcomeResult::Diverged(code)),
                    _ => ("applied".to_string(), OutcomeResult::Applied),
                };
                sent.verdict = v;
                out.sent.push(sent);
                outcomes.push(Outcome {
                    id: o.id.clone(),
                    result,
                });
            }
            out.records.extend(r.records.into_iter().map(|mut x| {
                if x.get("hour").is_none() {
                    x["hour"] = json!(hour);
                }
                x
            }));
        }
    }
    out.ms = t0.elapsed().as_secs_f64() * 1000.0;
    out
}

fn verdict(rec: &Recording, o: &Order) -> Option<String> {
    let army = o.args["army"].as_str().unwrap_or("");
    rec.verdicts.get(&format!("{} {army}", o.tool)).cloned()
}

/// What the recorded world shows at one read: divisions in an executing attack, divisions in no
/// plan of their army, the borders the wars read names uncovered, enemy and own force by tag.
#[derive(Clone, Debug, Default)]
pub struct WorldDay {
    pub at_war: BTreeSet<String>,
    pub attacking: BTreeSet<String>,
    /// divisions in no front, offensive or plan of their army or group (army name, division)
    pub untasked: BTreeMap<String, String>,
    /// (tag, own border state) a hostile border the read names uncovered
    pub empty_borders: BTreeSet<(String, u64)>,
    /// per enemy tag: (own divisions on its border, its divisions on the border, surrender progress)
    pub force: BTreeMap<String, (f64, f64, f64)>,
}

impl WorldDay {
    pub fn of(armies: &Value, wars: &Value) -> WorldDay {
        let mut w = WorldDay::default();
        for x in wars["wars"]["wars"].as_array().into_iter().flatten() {
            if let Some(t) = x["enemy"]["tag"].as_str() {
                w.at_war.insert(t.to_string());
                w.force.entry(t.to_string()).or_default().2 =
                    x["enemy_surrender_progress"].as_f64().unwrap_or(0.0);
            }
        }
        for b in wars["borders"].as_array().into_iter().flatten() {
            let Some(tag) = b["neighbour_tag"].as_str() else {
                continue;
            };
            if w.at_war.contains(tag) {
                let f = w.force.entry(tag.to_string()).or_default();
                f.0 += b["own_divisions_in_border_states"].as_f64().unwrap_or(0.0);
                f.1 += b["hostile_divisions_in_border_states"]
                    .as_f64()
                    .unwrap_or(0.0);
            }
            if b["hostile"].as_bool() == Some(true) {
                for s in b["uncovered_own_border_states"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.as_u64())
                {
                    w.empty_borders.insert((tag.to_string(), s));
                }
            }
        }
        let mut tasked: BTreeSet<String> = BTreeSet::new();
        let plans = armies["armies"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(armies["army_groups"].as_array().into_iter().flatten());
        for a in plans {
            for p in a["plan"].as_array().into_iter().flatten() {
                for d in p["division_ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| d.as_str())
                {
                    tasked.insert(d.to_string());
                }
                for o in p["offensives"].as_array().into_iter().flatten() {
                    for d in o["division_ids"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|d| d.as_str())
                    {
                        tasked.insert(d.to_string());
                        if p["executing"].as_bool() == Some(true)
                            || o["executing"].as_bool() == Some(true)
                        {
                            w.attacking.insert(d.to_string());
                        }
                    }
                }
            }
        }
        for a in armies["armies"].as_array().into_iter().flatten() {
            let name = a["army"].as_str().unwrap_or("").to_string();
            for d in a["divisions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|d| d.as_str())
            {
                if !tasked.contains(d) {
                    w.untasked.insert(d.to_string(), name.clone());
                }
            }
        }
        for u in armies["unassigned_by_state"]
            .as_array()
            .into_iter()
            .flatten()
        {
            for d in u["division_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|d| d.as_str())
            {
                w.untasked.insert(d.to_string(), String::new());
            }
        }
        w
    }
}

/// One game day of a replay: the lane's orders, holds and refusals, and the recorded world.
#[derive(Clone, Debug, Default)]
pub struct DayRow {
    pub day: i64,
    pub date: String,
    pub world: WorldDay,
    pub orders: Vec<Sent>,
    /// records that hold, stop, wait or name a fault (kind, rule or fault, subject)
    pub holds: Vec<Value>,
    /// armies an attack order of the lane names this day
    pub lane_attack_armies: BTreeSet<String>,
    /// divisions of the armies the lane orders to attack (from the day's first read)
    pub lane_attack_divisions: usize,
}

/// The kinds of records that hold, stop or wait (the reasons a day without an attack may carry).
pub const HOLD_KINDS: [&str; 7] = [
    "operation_wait",
    "operation_waiting",
    "war_held",
    "root_held",
    "defence_answer",
    "reserve",
    "supply_stop_futile",
];

pub fn date_of(hour: i64) -> String {
    let days = hour.div_euclid(24);
    let (y, mut d) = (days.div_euclid(365) - 5000, days.rem_euclid(365));
    let ml = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut m = 0;
    while m < 11 && d >= ml[m] {
        d -= ml[m];
        m += 1;
    }
    format!("{y}.{:02}.{:02}", m + 1, d + 1)
}

/// The replay folded into game days (each day's world from its first read at or before it).
pub fn days(rec: &Recording, rp: &Replay) -> Vec<DayRow> {
    let mut rows: BTreeMap<i64, DayRow> = BTreeMap::new();
    let (Some(first), Some(last)) = (rec.reads.first(), rec.reads.last()) else {
        return Vec::new();
    };
    for day in first.hour.div_euclid(DAY)..=last.hour.div_euclid(DAY) {
        let at = rec
            .reads
            .iter()
            .rev()
            .find(|r| r.hour.div_euclid(DAY) <= day)
            .unwrap_or(first);
        let world = WorldDay::of(&at.armies, rec.wars.get(at.wars).unwrap_or(&Value::Null));
        rows.insert(
            day,
            DayRow {
                day,
                date: date_of(day * DAY),
                world,
                ..Default::default()
            },
        );
    }
    for s in &rp.sent {
        if let Some(r) = rows.get_mut(&s.hour.div_euclid(DAY)) {
            if s.attacks() && s.verdict == "applied" {
                r.lane_attack_armies
                    .insert(s.army().unwrap_or("").to_string());
            }
            r.orders.push(s.clone());
        }
    }
    for x in &rp.records {
        let kind = x["kind"].as_str().unwrap_or("");
        if kind == "fault" || HOLD_KINDS.contains(&kind) {
            if let Some(r) = x["hour"]
                .as_i64()
                .and_then(|h| rows.get_mut(&h.div_euclid(DAY)))
            {
                r.holds.push(x.clone());
            }
        }
    }
    for r in rows.values_mut() {
        let at = rec
            .reads
            .iter()
            .rev()
            .find(|x| x.hour.div_euclid(DAY) <= r.day)
            .unwrap_or(first);
        r.lane_attack_divisions = at.armies["armies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| {
                a["army"].as_str().is_some_and(|n| {
                    r.lane_attack_armies.contains(n)
                        || a["army_group"]
                            .as_str()
                            .is_some_and(|g| r.lane_attack_armies.contains(g))
                })
            })
            .map(|a| a["divisions"].as_array().map_or(0, |d| d.len()))
            .sum();
    }
    rows.into_values().collect()
}

/// The day's orders as one comparable line (tool and arguments, sorted): two builds differ on a
/// day when these differ.
pub fn signature(r: &DayRow) -> Vec<String> {
    let mut v: Vec<String> = r
        .orders
        .iter()
        .map(|s| format!("{} {} {}", s.tool, s.args, s.verdict))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// One printable line per day plus the day's signature, as JSON (the trace two builds compare).
pub fn day_json(r: &DayRow) -> Value {
    let mut by_tool: BTreeMap<&str, usize> = BTreeMap::new();
    for s in &r.orders {
        *by_tool.entry(s.tool.as_str()).or_default() += 1;
    }
    let refused: Vec<String> = r
        .orders
        .iter()
        .filter(|s| s.verdict != "applied")
        .map(|s| format!("{} {}: {}", s.tool, s.army().unwrap_or(""), s.verdict))
        .collect();
    let mut holds: Vec<String> = r
        .holds
        .iter()
        .map(|x| {
            let what = x["fault"]
                .as_str()
                .or(x["rule"].as_str())
                .or(x["chosen"].as_str())
                .unwrap_or("");
            let subj = x["operation"]
                .as_str()
                .or(x["army"].as_str())
                .or(x["group"].as_str())
                .or(x["tag"].as_str())
                .unwrap_or("");
            format!("{}:{} {}", x["kind"].as_str().unwrap_or(""), what, subj)
        })
        .collect();
    holds.sort();
    holds.dedup();
    json!({"day": r.date, "at_war": r.world.at_war.len(), "orders": by_tool, "attack_armies": r.lane_attack_armies,
        "attack_divisions_lane": r.lane_attack_divisions, "attack_divisions_world": r.world.attacking.len(),
        "untasked_world": r.world.untasked.len(), "empty_borders": r.world.empty_borders.iter().map(|(t, s)| format!("{t}:{s}")).collect::<Vec<_>>(),
        "refused": refused, "holds": holds, "signature": signature(r)})
}

/// A recorder's recording (`recorder::hours`) replayed through the core's units lane (the enemy
/// reader included), every recorded hour's own picture, guard and joiner rows and plan. An order
/// this build gives as the recorded build gave it gets the live verdict; any other the gate's, else
/// applied. Returns the recording's armies and wars as reads (for [`days`]) and the replay.
pub fn run_hours(name: &str, hours: &[super::recorder::Hour]) -> (Recording, Replay) {
    use crate::exec_core::{Outcome as COutcome, Result_};
    let t0 = std::time::Instant::now();
    // the live verdict of each recorded order: "tool args" at its hour -> its result
    let mut live: BTreeMap<(i64, String), Value> = BTreeMap::new();
    let mut by_id: BTreeMap<String, Value> = BTreeMap::new();
    for h in hours {
        for o in &h.outcomes {
            by_id.insert(
                o["id"].as_str().unwrap_or("").to_string(),
                o["result"].clone(),
            );
        }
    }
    for h in hours {
        for o in &h.orders {
            if let Some(r) = by_id.get(o["id"].as_str().unwrap_or("")) {
                live.insert(
                    (
                        h.pic.hour,
                        format!("{} {}", o["tool"].as_str().unwrap_or(""), o["args"]),
                    ),
                    r.clone(),
                );
            }
        }
    }
    let mut lane = super::core_lane::UnitsCoreLane::default();
    let mut core = crate::exec_rules::Ledger::default();
    let rules: Vec<Box<dyn crate::exec_rules::Rule>> = vec![
        Box::new(crate::exec_rules::UnchangedCause),
        Box::new(crate::exec_rules::UndoPair),
    ];
    let mut outcomes: Vec<COutcome> = Vec::new();
    let mut out = Replay {
        name: name.to_string(),
        ..Default::default()
    };
    let mut rec = Recording {
        name: name.to_string(),
        ..Default::default()
    };
    for h in hours {
        if rec.player.is_empty() {
            rec.player = h
                .pic
                .get("clock")
                .and_then(|c| c["player"].as_str())
                .unwrap_or("")
                .to_string();
        }
        if let (Some(a), Some(w)) = (h.pic.get("armies"), h.pic.get("wars")) {
            let fresh = rec
                .reads
                .last()
                .is_none_or(|r| r.armies != *a || rec.wars.get(r.wars) != Some(w));
            if fresh {
                let idx = rec.wars.iter().position(|x| x == w).unwrap_or_else(|| {
                    rec.wars.push(w.clone());
                    rec.wars.len() - 1
                });
                rec.reads.push(Read {
                    hour: h.pic.hour,
                    armies: a.clone(),
                    wars: idx,
                    battles: None,
                    divisions: None,
                });
            }
        }
        lane.inner.joiners = h.joiners.clone();
        let d = lane.decide_with(&h.pic, h.guards.clone(), &h.plan, &outcomes);
        outcomes.clear();
        out.hours += 1;
        let hour = h.pic.hour;
        for c in &d.orders {
            let (_, refused) = crate::exec_rules::check_all(vec![c.clone()], &h.pic, &core, &rules);
            let mut sent = Sent {
                hour,
                tool: c.tool.clone(),
                args: c.args.clone(),
                object: c.objects.first().cloned().unwrap_or_default(),
                verdict: "applied".into(),
            };
            let res = if let Some((_, why)) = refused.first() {
                let name = why
                    .split_once(": ")
                    .map_or(why.as_str(), |x| x.0)
                    .to_string();
                sent.verdict = format!("gate:{name}");
                Result_::Refused(name)
            } else {
                let r = match live.get(&(hour, format!("{} {}", c.tool, c.args))) {
                    Some(v) if v["refused"].is_string() => {
                        Result_::Refused(v["refused"].as_str().unwrap_or("").to_string())
                    }
                    Some(v) if v["diverged"].is_string() => {
                        Result_::Diverged(v["diverged"].as_str().unwrap_or("").to_string())
                    }
                    _ => Result_::Applied,
                };
                core.record(
                    c,
                    &COutcome {
                        id: c.id.clone(),
                        lane: c.lane,
                        tool: c.tool.clone(),
                        hour,
                        result: r.clone(),
                    },
                );
                if let Result_::Refused(code) | Result_::Diverged(code) = &r {
                    sent.verdict = code.clone();
                }
                r
            };
            out.sent.push(sent);
            outcomes.push(COutcome {
                id: c.id.clone(),
                lane: c.lane,
                tool: c.tool.clone(),
                hour,
                result: res,
            });
        }
        out.records.extend(d.records.into_iter().map(|mut x| {
            if x.get("hour").is_none() {
                x["hour"] = json!(hour);
            }
            x
        }));
    }
    rec.lacks = vec![
        "reads the run did not make (the recording holds what the lane saw, nothing more)".into(),
    ];
    out.ms = t0.elapsed().as_secs_f64() * 1000.0;
    (rec, out)
}
