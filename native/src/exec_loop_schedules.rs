//! ORDER DELIVERY UNDER MANY POSTER SCHEDULES: one decision stream and one sequence of pictures,
//! driven through the outbox, the poster and the input queue under deterministic schedules (the
//! poster free every hour, late by k hours, bursty, one long block, the input worker late). The
//! orders that reach the game, per formation, must be the same set in the same order for every
//! schedule, or differ only by an order the picture itself invalidated or the lane's own newer
//! decision replaced (each difference named). An order that posts or not by the poster's load is
//! the fault. No wall clock: every schedule is a function of a seed and the game hour.

use super::*;
use std::cell::RefCell;

/// A snapshot server over a sequence of pictures: each hour serves that hour's sections as
/// recorded (a section's read error as the server reports it).
pub(super) struct PicServer {
    cur: RefCell<(GameHour, BTreeMap<String, crate::exec_core::Section>)>,
}

impl PicServer {
    pub(super) fn new() -> PicServer {
        PicServer {
            cur: RefCell::new((0, BTreeMap::new())),
        }
    }
    pub(super) fn at(
        &self,
        hour: GameHour,
        sections: &BTreeMap<String, crate::exec_core::Section>,
    ) {
        *self.cur.borrow_mut() = (hour, sections.clone());
    }
}

impl Tools for PicServer {
    fn call(&self, name: &str, _: &Value) -> Result<Value> {
        if name != "hoi4_snapshot" {
            return Err(Error::new("unknown_tool", name));
        }
        let (h, secs) = &*self.cur.borrow();
        let mut sections = json!({"clock": {"counter": h, "changed": true, "body": {"speed": 4, "paused": false}}});
        for (k, s) in secs {
            sections[k] = match &s.error {
                Some(e) => json!({"counter": s.counter, "hour": s.hour, "error": {"code": e}}),
                None => {
                    json!({"counter": s.counter, "hour": s.hour, "changed": true, "body": s.body.as_ref()})
                }
            };
        }
        Ok(
            json!({"date_raw": h, "image": {"generation": h}, "session": "single_player", "sections": sections}),
        )
    }
}

/// The decision stream: each decided hour's orders, handed to the core at the first hour the
/// lane decides at or after it (a shed hour loses nothing); every outcome the lane hears is kept.
/// LIKE A REAL LANE, asked again about an order past its tolerance (Deferred `...:asked`) it
/// decides again on the current picture: it re-emits every order it still wants (decided, not
/// ended, not withdrawn). It withdraws an order only by its own scripted choice (`withdraw`: from
/// that hour on it no longer wants it), never by default.
struct Stream {
    name: &'static str,
    sections: &'static [&'static str],
    at: BTreeMap<GameHour, Vec<Order>>,
    fate: std::sync::Arc<std::sync::Mutex<BTreeMap<String, Result_>>>,
    wants: BTreeMap<String, Order>,
    withdraw: BTreeMap<String, GameHour>,
}

impl Lane for Stream {
    fn name(&self) -> &'static str {
        self.name
    }
    fn sections(&self) -> &[&'static str] {
        self.sections
    }
    fn due(&self, _: &Picture, _: &dyn Memory) -> bool {
        true
    }
    fn decide(
        &mut self,
        p: &Picture,
        _: &dyn Memory,
        _: &Value,
        out: &[Outcome],
        _: &[Assumption],
    ) -> Decision {
        let mut fate = self.fate.lock().unwrap();
        let mut again = Vec::new();
        for o in out {
            fate.insert(o.id.clone(), o.result.clone());
            match &o.result {
                Result_::Pending => {}
                Result_::Deferred(w) if w.ends_with(":asked") => {
                    let still = self.withdraw.get(&o.id).is_none_or(|h| *h > p.hour);
                    match self.wants.get(&o.id) {
                        Some(w) if still => again.push(w.clone()),
                        _ => {
                            self.wants.remove(&o.id);
                        }
                    }
                }
                _ => {
                    self.wants.remove(&o.id);
                }
            }
        }
        let later = self.at.split_off(&(p.hour + 1));
        let mut orders: Vec<Order> = std::mem::replace(&mut self.at, later)
            .into_values()
            .flatten()
            .collect();
        for o in &orders {
            self.wants.insert(o.id.clone(), o.clone());
        }
        orders.splice(0..0, again);
        Decision {
            orders,
            ..Default::default()
        }
    }
}

/// A deterministic generator (splitmix64).
struct Seq(u64);

impl Seq {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }
}

/// How long the poster (or the input worker) holds what it took, in game hours, by schedule.
#[derive(Clone, Debug)]
pub(super) enum Schedule {
    /// answered before the next hour
    Free,
    /// every post holds the poster k hours more
    Late(GameHour),
    /// mostly free; now and then a post of 2..=max hours (seeded)
    Bursty(u64, GameHour),
    /// free, except one block of `len` hours from `at` (hour offset from the start): a batch
    /// handed over inside it is answered at its end (a full run's read, a 1.76 s mouse order at speed)
    Block(GameHour, GameHour),
}

impl Schedule {
    fn hold(&self, rng: &mut Seq, offset: GameHour) -> GameHour {
        match self {
            Schedule::Free => 0,
            Schedule::Late(k) => *k,
            Schedule::Bursty(_, max) => {
                if rng.below(4) == 0 {
                    2 + rng.below((*max - 1).max(1) as u64) as GameHour
                } else {
                    0
                }
            }
            Schedule::Block(at, len) => {
                if offset >= *at && offset < at + len {
                    at + len - offset
                } else {
                    0
                }
            }
        }
    }
    fn seed(&self) -> u64 {
        match self {
            Schedule::Bursty(s, _) => *s,
            Schedule::Free => 1,
            Schedule::Late(k) => 100 + *k as u64,
            Schedule::Block(a, l) => 1000 + (*a as u64) * 1000 + *l as u64,
        }
    }
    pub(super) fn name(&self) -> String {
        format!("{self:?}")
    }
}

/// The schedules every property run drives: free, late by 1..=late, bursty (seeded), one long
/// block at several offsets, crossed with an input worker free or late.
pub(super) fn schedules(
    late: GameHour,
    bursty: u64,
    blocks: &[(GameHour, GameHour)],
) -> Vec<(Schedule, Schedule)> {
    let mut out = vec![(Schedule::Free, Schedule::Free)];
    for k in 1..=late {
        out.push((Schedule::Late(k), Schedule::Free));
    }
    for s in 0..bursty {
        out.push((Schedule::Bursty(s, 12), Schedule::Bursty(s + 7_000, 8)));
    }
    for (at, len) in blocks {
        out.push((Schedule::Block(*at, *len), Schedule::Free));
    }
    out.push((Schedule::Free, Schedule::Late(9)));
    out
}

/// What one schedule gave: the ids that reached the game (posted and answered, or run by the
/// input worker) with their hour, in order; and every id's last outcome the lane heard.
#[derive(Default, Debug)]
pub(super) struct Delivery {
    pub reached: Vec<(String, GameHour)>,
    pub fate: BTreeMap<String, Result_>,
    pub waiting_at_end: Vec<String>,
    /// the arguments each order reached the game with (an order narrowed while it waited has fewer divisions)
    pub posted: BTreeMap<String, Value>,
    /// the hours' `unaccounted` summed (orders that left the core with no accounted end)
    pub unaccounted: usize,
    /// orders asked again past their kind's tolerance (the hours' `stale_cut` summed)
    pub asked: usize,
}

/// THE ACCOUNTING of one run: every decided order (of every lane's stream) ends reached (posted
/// and answered, or run by the input worker), refused or diverged with a reason, replaced
/// (superseded), judged by the picture, or withdrawn by its lane with a row. The rest, named.
pub(super) fn unaccounted_orders(lanes: &[LaneStream], d: &Delivery) -> Vec<String> {
    let reached: BTreeSet<&str> = d.reached.iter().map(|(i, _)| i.as_str()).collect();
    lanes
        .iter()
        .flat_map(|(_, at, _)| at.values().flatten())
        .filter(|o| !reached.contains(o.id.as_str()))
        .filter_map(|o| {
            let w = why_not(d, &o.id);
            let ok = w.starts_with("picture:")
                || w == "lane:superseded"
                || w == "lane:withdrawn"
                || w.starts_with("fault:Refused")
                || w.starts_with("fault:Diverged");
            (!ok).then(|| format!("{} {}: {w}", o.id, o.tool))
        })
        .collect()
}

/// Whether the batch answer sends an order to the input queue (no in-process route): a
/// deterministic share of the moves (the live beds' army_move went by the input at times).
fn by_input(o: &Order) -> bool {
    o.tool == "hoi4_army_move"
        && o.id
            .bytes()
            .fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32))
            % 3
            == 0
}

/// One run: the stream decided per hour, the pictures per hour (`pics`, in hour order), the
/// poster and the input worker on their schedules. After the last picture the run goes on, on
/// that picture with both free, until nothing waits (at most `tail` hours).
pub(super) fn deliver(
    stream: &BTreeMap<GameHour, Vec<Order>>,
    pics: &[(GameHour, BTreeMap<String, crate::exec_core::Section>)],
    sections: &'static [&'static str],
    poster: &Schedule,
    input: &Schedule,
    tail: GameHour,
) -> Delivery {
    deliver_lanes(
        &[("units", stream.clone(), BTreeMap::new())],
        pics,
        sections,
        poster,
        input,
        tail,
    )
}

/// One lane's scripted stream: its name, its decisions by hour, the hours it withdraws orders.
pub(super) type LaneStream = (
    &'static str,
    BTreeMap<GameHour, Vec<Order>>,
    BTreeMap<String, GameHour>,
);
/// Orders decided per game hour.
type Script = BTreeMap<GameHour, Vec<Order>>;
/// Pictures (sections by name) per game hour.
type Pictures = Vec<(GameHour, BTreeMap<String, crate::exec_core::Section>)>;

/// [`deliver`] with several lanes, each its own stream.
pub(super) fn deliver_lanes(
    lanes: &[LaneStream],
    pics: &[(GameHour, BTreeMap<String, crate::exec_core::Section>)],
    sections: &'static [&'static str],
    poster: &Schedule,
    input: &Schedule,
    tail: GameHour,
) -> Delivery {
    let fate = std::sync::Arc::new(std::sync::Mutex::new(BTreeMap::new()));
    let (tx, batches) = std::sync::mpsc::channel::<PostBatch>();
    let (answer, rx) = std::sync::mpsc::channel::<PostAnswer>();
    let mut core = Core::new("run-schedules", None);
    core.beside = true;
    core.post = Some(tx);
    core.answers = Some(rx);
    for (name, at, withdraw) in lanes {
        core.add_lane(Box::new(Stream {
            name,
            sections,
            at: at.clone(),
            fate: fate.clone(),
            wants: BTreeMap::new(),
            withdraw: withdraw.clone(),
        }));
    }
    let plan = json!({"speed": {"max": 5}, "executor": {"core": true}});
    let s = PicServer::new();
    let mut prng = Seq(poster.seed());
    let mut irng = Seq(input.seed());
    let mut out = Delivery::default();
    // the batch in the poster's hand and the hour it answers; the input worker's free hour
    let mut hand: Option<(PostBatch, GameHour)> = None;
    let mut input_free: GameHour = GameHour::MIN;
    let Some(first) = pics.first().map(|p| p.0) else {
        return out;
    };
    let last = pics.last().map_or(first, |p| p.0);
    let mut idx = 0;
    let mut h = first;
    let mut ids_of: BTreeMap<String, Order> = BTreeMap::new();
    for o in lanes.iter().flat_map(|(_, at, _)| at.values().flatten()) {
        ids_of.insert(o.id.clone(), o.clone());
    }
    loop {
        while idx + 1 < pics.len() && pics[idx + 1].0 <= h {
            idx += 1;
        }
        // the poster answers the batch it held, before this hour's picture
        if let Some((b, until)) = hand.take() {
            if until <= h {
                for (id, w) in b
                    .ids
                    .iter()
                    .zip(b.args["orders"].as_array().into_iter().flatten())
                {
                    out.posted.insert(id.clone(), w["args"].clone());
                }
                let results: Vec<Value> = b
                    .ids
                    .iter()
                    .map(|id| {
                        let routed = ids_of.get(id).is_some_and(by_input);
                        if routed {
                            json!({"id": wire_id(id), "result": "refused", "code": "ui_route_only"})
                        } else {
                            out.reached.push((id.clone(), b.hour));
                            json!({"id": wire_id(id), "result": "applied", "code": null})
                        }
                    })
                    .collect();
                let lags = batch_lags(&b, h);
                answer
                    .send(PostAnswer {
                        ids: b.ids.clone(),
                        hour: b.hour,
                        answer: Ok(json!({"results": results})),
                        ms: 1_000.0,
                        lags,
                    })
                    .unwrap();
            } else {
                hand = Some((b, until));
            }
        }
        s.at(h, &pics[idx].1);
        if let Some(r) = core.hour(&s, &plan, "L").unwrap() {
            out.unaccounted += r.unaccounted;
            out.asked += r.stale_cut;
        }
        // the input worker, when free, runs what the queue holds (each order checked at its run)
        if h >= input_free {
            let ran = core.take_ui_queue();
            if !ran.is_empty() {
                input_free = h + 1 + input.hold(&mut irng, h - first);
            }
            for (o, _) in ran {
                out.reached.push((o.id.clone(), h));
                out.posted.insert(o.id.clone(), o.args.clone());
                core.ui_ran(o, h, Ok(json!({"status": "Verified"})));
            }
        }
        // a batch handed over this hour: the poster takes it now and answers after its hold
        while let Ok(b) = batches.try_recv() {
            let held = if h > last {
                0
            } else {
                poster.hold(&mut prng, h - first)
            };
            hand = Some((b, h + 1 + held));
        }
        let idle = hand.is_none()
            && core.in_flight.is_empty()
            && core.outbox.is_empty()
            && core.ui_queue.is_empty()
            && core.asking.is_empty();
        if h >= last && (idle || h >= last + tail) {
            break;
        }
        h += 1;
    }
    out.waiting_at_end = core
        .outbox
        .iter()
        .chain(core.ui_queue.iter())
        .map(|(o, _)| o.id.clone())
        .chain(core.in_flight.keys().cloned())
        .chain(core.asking.iter().map(|a| a.order.id.clone()))
        .collect();
    out.fate = fate.lock().unwrap().clone();
    out
}

/// The formation an order acts on: its army, its group, its armies, else its state, else its objects.
pub(super) fn formation(o: &Order) -> String {
    let a = &o.args;
    if let Some(x) = a["army"].as_str() {
        return format!("army:{x}");
    }
    if let Some(x) = a["group"].as_str().or(a["army_group"].as_str()) {
        return format!("group:{x}");
    }
    if let Some(v) = a["armies"].as_array() {
        return format!(
            "armies:{}",
            v.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("+")
        );
    }
    if let Some(s) = a["state_id"].as_u64() {
        return format!("state:{s}");
    }
    if o.objects.is_empty() {
        o.tool.clone()
    } else {
        o.objects.join(",")
    }
}

/// Why an order did not reach the game in one schedule, named: by the picture (judged), by the
/// lane's own newer decision (superseded), or by the schedule (age, a ledger refusal, still
/// waiting at the end): the last three are the fault.
pub(super) fn why_not(d: &Delivery, id: &str) -> String {
    if d.waiting_at_end.iter().any(|x| x == id) {
        return "fault:waiting_at_end".into();
    }
    match d.fate.get(id) {
        Some(Result_::Deferred(w)) if w.starts_with("judged_at_post:") => format!("picture:{w}"),
        Some(Result_::Deferred(w)) if w.starts_with("superseded") => "lane:superseded".into(),
        Some(Result_::Deferred(w))
            if w.starts_with("stale_at_post:") && w.ends_with(":withdrawn") =>
        {
            "lane:withdrawn".into()
        }
        Some(Result_::Deferred(w)) if w.starts_with("stale_at_post:") => {
            "fault:stale_at_post".into()
        }
        Some(r) => format!("fault:{r:?}"),
        None => "fault:no_outcome".into(),
    }
}

/// The effect an order has on the game: its tool, objects and arguments. Two decisions of the
/// same effect under different ids (the lane decided it again; the ledger refused the copy as
/// already standing or still pending) are one effect reaching the game.
pub(super) fn effect_of(o: &Order) -> String {
    format!("{}|{}|{}", o.tool, o.objects.join(","), o.args)
}

/// THE PROPERTY over all schedules against the first (the poster and input free every hour),
/// effect by effect ([`effect_of`]): an effect that reached the game in one and not in the other
/// is named by [`why_not`] of its decisions in the run where it did not (named: the picture
/// judged it, or the lane's newer decision replaced it; else the schedule alone: a fault); per
/// formation, the effects that reached the game in both come in the same order.
#[derive(Default, Debug)]
pub(super) struct Verdict {
    pub faults: BTreeMap<String, usize>,
    pub named: BTreeMap<String, usize>,
    pub reorders: BTreeMap<String, usize>,
    pub examples: Vec<String>,
}

pub(super) fn compare(
    stream: &BTreeMap<GameHour, Vec<Order>>,
    runs: &[(String, Delivery)],
) -> Verdict {
    let mut v = Verdict::default();
    let by_id: BTreeMap<&str, &Order> = stream
        .values()
        .flatten()
        .map(|o| (o.id.as_str(), o))
        .collect();
    let mut ids_of: BTreeMap<String, Vec<&Order>> = BTreeMap::new();
    for o in stream.values().flatten() {
        ids_of.entry(effect_of(o)).or_default().push(o);
    }
    let Some((_, base)) = runs.first() else {
        return v;
    };
    // the effects that reached the game, in the order they first did
    let effects = |d: &Delivery| {
        let mut seq: Vec<(String, &Order)> = Vec::new();
        let mut seen = BTreeSet::new();
        for (id, _) in &d.reached {
            if let Some(o) = by_id.get(id.as_str()) {
                if seen.insert(effect_of(o)) {
                    seq.push((effect_of(o), *o));
                }
            }
        }
        (seq, seen)
    };
    let (base_seq, base_set) = effects(base);
    for (name, d) in &runs[1..] {
        let (seq, set) = effects(d);
        for (e, orders) in &ids_of {
            let (inb, ins) = (base_set.contains(e), set.contains(e));
            if inb == ins {
                continue;
            }
            // the run where it did not reach names why, by the best-named of its decisions
            let missing = if inb { d } else { base };
            let whys: Vec<String> = orders.iter().map(|o| why_not(missing, &o.id)).collect();
            let why = whys
                .iter()
                .find(|w| !w.starts_with("fault:"))
                .or(whys.first())
                .cloned()
                .unwrap_or_default();
            let key = format!("{}|{}", orders[0].tool, why);
            if why.starts_with("fault:") {
                *v.faults.entry(key).or_default() += 1;
                if v.examples.len() < 16 {
                    v.examples.push(format!(
                        "{name}: {} {} reached in base {inb}, here {ins}: {whys:?}",
                        orders[0].id, orders[0].tool
                    ));
                }
            } else {
                *v.named.entry(key).or_default() += 1;
            }
        }
        // per formation, the common effects in the same order
        let per = |sq: &[(String, &Order)]| {
            let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (e, o) in sq {
                if base_set.contains(e) && set.contains(e) {
                    m.entry(formation(o)).or_default().push(e.clone());
                }
            }
            m
        };
        let (pb, ps) = (per(&base_seq), per(&seq));
        for (f, s) in &pb {
            if ps.get(f) != Some(s) {
                *v.reorders.entry(f.clone()).or_default() += 1;
                if v.examples.len() < 16 {
                    let here = ps.get(f).cloned().unwrap_or_default();
                    let k = s
                        .iter()
                        .zip(here.iter())
                        .position(|(x, y)| x != y)
                        .unwrap_or(s.len().min(here.len()));
                    let short = |e: Option<&String>| {
                        e.map_or("-".to_string(), |e| e.chars().take(140).collect())
                    };
                    v.examples.push(format!(
                        "{name}: {f} first differs at {k} of {}: base {} | here {}",
                        s.len(),
                        short(s.get(k)),
                        short(here.get(k))
                    ));
                }
            }
        }
    }
    v
}

/// ORDER WITHIN ONE ARMY in one run: per army or group chain ([`chains_of`]), the orders that
/// reached the game come in their decision order (stream hour, then place). Every break, named.
pub(super) fn army_order_breaks(
    stream: &BTreeMap<GameHour, Vec<Order>>,
    d: &Delivery,
) -> Vec<String> {
    let rank: BTreeMap<&str, (usize, &Order)> = stream
        .values()
        .flatten()
        .enumerate()
        .map(|(i, o)| (o.id.as_str(), (i, o)))
        .collect();
    let mut last: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut out = Vec::new();
    for (id, _) in &d.reached {
        let Some((r, o)) = rank.get(id.as_str()).copied() else {
            continue;
        };
        for k in chains_of(o)
            .into_iter()
            .filter(|k| k.starts_with("army:") || k.starts_with("army_group:"))
        {
            match last.get(&k) {
                Some((p, pid)) if *p > r => out.push(format!(
                    "{k}: {id} (decided #{r}) reached after {pid} (#{p})"
                )),
                _ => {
                    last.insert(k, (r, id.clone()));
                }
            }
        }
    }
    out
}

/// The judged kinds' faults (the tools the picture judges: their fate may never turn on the schedule).
pub(super) fn judged_faults(v: &Verdict) -> BTreeMap<String, usize> {
    v.faults
        .iter()
        .filter(|(k, _)| judged_by_picture(k.split('|').next().unwrap_or("")))
        .map(|(k, n)| (k.clone(), *n))
        .collect()
}

// ---- the Polish beds' hours as a stream and pictures (runs in the gate, no recording needed) ----

fn sections_of(v: Value, hour: GameHour) -> BTreeMap<String, crate::exec_core::Section> {
    v.as_object()
        .unwrap()
        .iter()
        .map(|(k, b)| {
            (
                k.clone(),
                crate::exec_core::Section {
                    counter: hour as u64,
                    body: std::sync::Arc::new(b.clone()),
                    hour,
                    error: None,
                },
            )
        })
        .collect()
}

/// The Polish beds' structure orders (60791076), the army moves (60791081), a group creation of
/// the two armies (60791090) and Army 2's next move (60791095); the armies read as decided until
/// 60791100, when Army 2's moved divisions stand at the first move's province.
fn poland_stream() -> (Script, Pictures) {
    use super::tests::{
        poland_moves_1081, poland_picture, poland_structure_1076, unit_order, POLAND_A2_MOVE,
    };
    let mut stream = BTreeMap::new();
    stream.insert(60791076, poland_structure_1076());
    stream.insert(60791081, poland_moves_1081());
    stream.insert(
        60791090,
        vec![unit_order(
            "u:60791090:group",
            "hoi4_army_group_create",
            json!({"armies": ["Army 1", "Army 2"]}),
            &["army:Army 1", "army:Army 2"],
        )],
    );
    let divs: Vec<String> = POLAND_A2_MOVE
        .iter()
        .map(|d| format!("division:{d}"))
        .collect();
    let divs: Vec<&str> = divs.iter().map(String::as_str).collect();
    stream.insert(60791095, vec![unit_order("u:60791095:a2next", "hoi4_army_move",
        json!({"army": "Army 2", "divisions": POLAND_A2_MOVE, "state_id": 7, "province_id": 3700, "hold": true}), &divs)]);
    let mut pics = Vec::new();
    for h in 60791075..=60791120 {
        let mut p = poland_picture(false);
        if h >= 60791100 {
            for r in p["divisions"]["divisions"].as_array_mut().unwrap() {
                if POLAND_A2_MOVE.contains(&r["id"].as_str().unwrap()) {
                    r["province_id"] = json!(3600);
                }
            }
        }
        pics.push((h, sections_of(p, h)));
    }
    (stream, pics)
}

const POLAND_SECTIONS: &[&str] = &["armies", "divisions"];

fn poland_runs() -> (Script, Vec<(String, Delivery)>) {
    let (stream, pics) = poland_stream();
    let runs: Vec<(String, Delivery)> = schedules(10, 24, &[(1, 30), (5, 30), (6, 12), (14, 20)])
        .into_iter()
        .map(|(p, i)| {
            (
                format!("{}/{}", p.name(), i.name()),
                deliver(&stream, &pics, POLAND_SECTIONS, &p, &i, 48),
            )
        })
        .collect();
    (stream, runs)
}

/// THE SAME ORDERS REACH THE GAME, IN THE SAME ORDER PER FORMATION, UNDER EVERY SCHEDULE: the
/// Polish beds' structure orders, moves, group creation and next move, driven through the outbox,
/// the poster and the input queue with the poster free, late by 1..10 hours, bursty (24 seeds),
/// blocked 12..30 hours at three offsets and the input worker late. No unit order's fate turns on
/// the schedule; the one difference is Army 2's first move, satisfied by the picture when it had
/// not posted by 60791100 (named: divisions at target).
#[test]
fn poland_beds_the_orders_that_reach_the_game_are_the_same_under_every_poster_schedule() {
    let (stream, runs) = poland_runs();
    let v = compare(&stream, &runs);
    assert!(
        v.faults.is_empty(),
        "the schedule alone changed what reached the game: {:?}\n{}",
        v.faults,
        v.examples.join("\n")
    );
    assert!(
        v.reorders.is_empty(),
        "the schedule changed the order per formation: {:?}\n{}",
        v.reorders,
        v.examples.join("\n")
    );
    assert!(
        v.named
            .keys()
            .all(|k| k.contains("picture:") || k.contains("lane:superseded")),
        "{:?}",
        v.named
    );
    for (name, d) in &runs {
        assert!(
            d.waiting_at_end.is_empty(),
            "{name}: {:?}",
            d.waiting_at_end
        );
        let breaks = army_order_breaks(&stream, d);
        assert!(
            breaks.is_empty(),
            "{name}: an army's orders reached the game out of their decision order: {breaks:?}"
        );
    }
    // the late schedules do differ in what the picture judged (the property is not vacuous)
    assert!(
        v.named
            .contains_key("hoi4_army_move|picture:judged_at_post:satisfied:divisions_at_target"),
        "{:?}",
        v.named
    );
}

fn lane_order(lane: &'static str, id: &str, tool: &str, args: Value, objects: &[&str]) -> Order {
    let mut o = Order::new(lane, id.to_string(), tool, args);
    o.objects = objects.iter().map(|x| x.to_string()).collect();
    o.cause = id.to_string();
    o
}

/// The Polish beds' unit stream beside an air lane and a research lane (kinds the picture does not
/// judge: only their tolerance of a game day stands between their decision and the post), each
/// decided in the first hours; `withdraw` names the air lane's own choice to drop one later.
fn mixed_lanes(withdraw: Option<GameHour>) -> (Vec<LaneStream>, Pictures) {
    let (units, pics) = poland_stream();
    let mut air = BTreeMap::new();
    air.insert(
        60791077,
        vec![
            lane_order(
                "air",
                "a:cas:87",
                "hoi4_air_mission",
                json!({"wing": "w1", "mission": "cas", "state_id": 87}),
                &["wing:w1"],
            ),
            lane_order(
                "air",
                "a:sup:7",
                "hoi4_air_mission",
                json!({"wing": "w2", "mission": "air_superiority", "state_id": 7}),
                &["wing:w2"],
            ),
        ],
    );
    air.insert(
        60791082,
        vec![lane_order(
            "air",
            "a:cas:98",
            "hoi4_air_mission",
            json!({"wing": "w3", "mission": "cas", "state_id": 98}),
            &["wing:w3"],
        )],
    );
    let mut research = BTreeMap::new();
    research.insert(
        60791078,
        vec![lane_order(
            "research",
            "r:radio",
            "hoi4_research_start",
            json!({"technology": "radio", "slot": 0}),
            &["slot:0"],
        )],
    );
    let w: BTreeMap<String, GameHour> = withdraw
        .map(|h| ("a:cas:98".to_string(), h))
        .into_iter()
        .collect();
    (
        vec![
            ("units", units, BTreeMap::new()),
            ("air", air, w),
            ("research", research, BTreeMap::new()),
        ],
        pics,
    )
}

fn mixed_runs(
    lanes: &[LaneStream],
    pics: &[(GameHour, BTreeMap<String, crate::exec_core::Section>)],
) -> Vec<(String, Delivery)> {
    schedules(10, 24, &[(1, 30), (5, 30), (6, 12), (14, 20), (2, 40)])
        .into_iter()
        .map(|(p, i)| {
            (
                format!("{}/{}", p.name(), i.name()),
                deliver_lanes(lanes, pics, POLAND_SECTIONS, &p, &i, 72),
            )
        })
        .collect()
}

/// NO SILENT ABANDON FOR ANY KIND: under every schedule (the poster blocked up to 40 game hours,
/// past the air and research kinds' tolerance of a day) no order ends dropped for its age
/// (`stale_at_post` 0 for every kind) and no decided order is unaccounted (each reached the game,
/// was refused with a reason, replaced, judged by the picture, or withdrawn by its lane with a
/// row); the hours' `unaccounted` counter is 0. Their lanes were asked again (the blocks do age
/// them), confirmed them on the current picture, and the same effects reached the game.
#[test]
fn every_kind_past_its_tolerance_is_asked_again_and_never_dropped_unaccounted_under_every_schedule()
{
    let (lanes, pics) = mixed_lanes(None);
    let runs = mixed_runs(&lanes, &pics);
    let all: BTreeMap<GameHour, Vec<Order>> = lanes
        .iter()
        .flat_map(|(_, at, _)| at.iter().map(|(h, v)| (*h, v.clone())))
        .fold(BTreeMap::new(), |mut m, (h, v)| {
            m.entry(h).or_insert_with(Vec::new).extend(v);
            m
        });
    let v = compare(&all, &runs);
    assert!(
        v.faults.is_empty(),
        "the schedule alone changed what reached the game: {:?}\n{}",
        v.faults,
        v.examples.join("\n")
    );
    assert!(
        v.reorders.is_empty(),
        "{:?}\n{}",
        v.reorders,
        v.examples.join("\n")
    );
    let mut asked = 0;
    for (name, d) in &runs {
        let stale: Vec<&String> = d
            .fate
            .iter()
            .filter(|(_, r)| why_not_result(r) == "fault:stale_at_post")
            .map(|(i, _)| i)
            .collect();
        assert!(stale.is_empty(), "{name}: dropped for their age: {stale:?}");
        assert_eq!(d.unaccounted, 0, "{name}");
        assert!(
            unaccounted_orders(&lanes, d).is_empty(),
            "{name}: {:?}",
            unaccounted_orders(&lanes, d)
        );
        assert!(
            d.waiting_at_end.is_empty(),
            "{name}: {:?}",
            d.waiting_at_end
        );
        for id in ["a:cas:87", "a:sup:7", "a:cas:98", "r:radio"] {
            assert!(
                d.reached.iter().any(|(i, _)| i == id),
                "{name}: {id} never reached the game: {:?}",
                d.fate.get(id)
            );
        }
        asked += d.asked;
    }
    assert!(
        asked > 0,
        "the blocks aged no order past its tolerance: the property is vacuous"
    );
}

/// A LANE'S OWN WITHDRAWAL is the one way an asked order ends unsent: the air lane no longer wants
/// one mission from a later hour; where the poster's block aged it past its day it ends withdrawn
/// (named `lane:withdrawn`, a row `asked_settled`), where it posted in time it reached the game.
#[test]
fn an_asked_order_ends_withdrawn_only_by_its_lanes_choice() {
    let (lanes, pics) = mixed_lanes(Some(60791100));
    let runs = mixed_runs(&lanes, &pics);
    let all: BTreeMap<GameHour, Vec<Order>> = lanes
        .iter()
        .flat_map(|(_, at, _)| at.iter().map(|(h, v)| (*h, v.clone())))
        .fold(BTreeMap::new(), |mut m, (h, v)| {
            m.entry(h).or_insert_with(Vec::new).extend(v);
            m
        });
    let v = compare(&all, &runs);
    assert!(
        v.faults.is_empty(),
        "{:?}\n{}",
        v.faults,
        v.examples.join("\n")
    );
    assert!(
        v.named.contains_key("hoi4_air_mission|lane:withdrawn"),
        "{:?}",
        v.named
    );
    for (name, d) in &runs {
        assert_eq!(d.unaccounted, 0, "{name}");
        assert!(
            unaccounted_orders(&lanes, d).is_empty(),
            "{name}: {:?}",
            unaccounted_orders(&lanes, d)
        );
    }
}

fn why_not_result(r: &Result_) -> String {
    let mut d = Delivery::default();
    d.fate.insert(String::new(), r.clone());
    why_not(&d, "")
}

/// A RECORDED WAR UNDER MANY SCHEDULES (open loop): `DELIVERY_SCHEDULES=<recorder dir>[;<dir>]`
/// drives each recording's unit decision stream and pictures under the schedules and prints one
/// JSON line per recording (faults by tool, named differences, reorders); it fails on any fault
/// of a kind the picture judges. Optional `DELIVERY_SCHEDULES_HOURS=<from>-<to>` bounds the hours.
#[test]
fn delivery_schedules_from_the_environment() {
    let Ok(dirs) = std::env::var("DELIVERY_SCHEDULES") else {
        return;
    };
    let bound: Option<(GameHour, GameHour)> = std::env::var("DELIVERY_SCHEDULES_HOURS")
        .ok()
        .and_then(|s| {
            let (a, b) = s.split_once('-')?;
            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
        });
    let mut bad = Vec::new();
    for dir in dirs.split(';').filter(|d| !d.trim().is_empty()) {
        let text =
            crate::exec_units::recorder::read_dir(std::path::Path::new(dir.trim())).join("\n");
        let hours = crate::exec_units::recorder::hours(&text);
        let mut stream: BTreeMap<GameHour, Vec<Order>> = BTreeMap::new();
        let mut pics = Vec::new();
        for h in &hours {
            if bound.is_some_and(|(a, b)| h.pic.hour < a || h.pic.hour > b) {
                continue;
            }
            let orders: Vec<Order> = h
                .orders
                .iter()
                .map(|r| {
                    let mut o = Order::new(
                        "units",
                        r["id"].as_str().unwrap_or("").to_string(),
                        r["tool"].as_str().unwrap_or(""),
                        r["args"].clone(),
                    );
                    o.objects = r["objects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect();
                    o.cause = r["cause"].as_str().unwrap_or("").to_string();
                    o
                })
                .collect();
            if !orders.is_empty() {
                stream.entry(h.pic.hour).or_default().extend(orders);
            }
            let keep: BTreeMap<String, crate::exec_core::Section> = h
                .pic
                .sections
                .iter()
                .filter(|(k, _)| RECORDED_SECTIONS.contains(&k.as_str()))
                .map(|(k, s)| (k.clone(), s.clone()))
                .collect();
            pics.push((h.pic.hour, keep));
        }
        let runs: Vec<(String, Delivery)> = schedules(8, 6, &[(24, 30), (200, 160), (400, 48)])
            .into_iter()
            .map(|(p, i)| {
                (
                    format!("{}/{}", p.name(), i.name()),
                    deliver(&stream, &pics, RECORDED_SECTIONS, &p, &i, 72),
                )
            })
            .collect();
        let v = compare(&stream, &runs);
        let reached: Vec<(String, usize)> = runs
            .iter()
            .map(|(n, d)| (n.clone(), d.reached.len()))
            .collect();
        let waiting: usize = runs.iter().map(|(_, d)| d.waiting_at_end.len()).sum();
        let breaks: usize = runs
            .iter()
            .map(|(_, d)| army_order_breaks(&stream, d).len())
            .sum();
        // the breaks by the two tools (later decided -> earlier decided) and a few in full
        let mut break_kinds: BTreeMap<String, usize> = BTreeMap::new();
        let mut break_examples: Vec<String> = Vec::new();
        let tool_of: BTreeMap<&str, &str> = stream
            .values()
            .flatten()
            .map(|o| (o.id.as_str(), o.tool.as_str()))
            .collect();
        for (n, d) in &runs {
            for b in army_order_breaks(&stream, d) {
                let ids: Vec<&str> = b
                    .split_whitespace()
                    .filter(|w| w.starts_with("u:"))
                    .collect();
                let key = ids
                    .iter()
                    .map(|i| *tool_of.get(i).unwrap_or(&"?"))
                    .collect::<Vec<_>>()
                    .join(" before ");
                *break_kinds.entry(key).or_default() += 1;
                if break_examples.len() < 6 {
                    break_examples.push(format!("{n}: {b}"));
                }
            }
        }
        println!(
            "{}",
            json!({"recording": dir, "hours": pics.len(), "orders": stream.values().map(Vec::len).sum::<usize>(), "schedules": runs.len(),
            "reached": reached, "waiting_at_end": waiting, "army_order_breaks": breaks, "faults": v.faults, "judged_faults": judged_faults(&v), "named": v.named,
            "reorders": v.reorders.len(), "examples": v.examples, "break_kinds": break_kinds, "break_examples": break_examples})
        );
        if !judged_faults(&v).is_empty() {
            bad.push(dir.to_string());
        }
    }
    assert!(
        bad.is_empty(),
        "a judged kind's fate turned on the schedule in {bad:?}"
    );
}

/// The recorded sections the replay serves: what the picture judges the unit orders on.
const RECORDED_SECTIONS: &[&str] = &["armies", "divisions"];

// ---- the plan kinds (fronts, arrows, execution, merge) under the same schedules ----

/// The Polish beds' armies read with Army Group 1 (Army 1 and Army 2) and its plan: a front (id 4)
/// with an arrow (id 53) to state 87, not executing; Army 3 (one division) beside it. From
/// `arrow_98` an arrow (id 60) to state 98 stands; from `arrow_gone` the arrow 53 is gone.
fn poland_plan_picture(h: GameHour, arrow_98: GameHour, arrow_gone: GameHour) -> Value {
    use super::tests::poland_picture;
    let mut p = poland_picture(false);
    let armies = p["armies"]["armies"].as_array_mut().unwrap();
    for a in armies.iter_mut() {
        a["army_group"] = json!("Army Group 1");
    }
    armies.push(json!({"army": "Army 3", "divisions": ["d3a"], "plan": []}));
    let mut arrows = Vec::new();
    if h < arrow_gone {
        arrows.push(json!({"id": 53, "executing": false, "target": {"states": [87]}}));
    }
    if h >= arrow_98 {
        arrows.push(json!({"id": 60, "executing": false, "target": {"states": [98]}}));
    }
    p["armies"]["army_groups"] = json!([{"army_group": "Army Group 1", "plan": [{"id": 4, "kind": "front", "executing": false,
        "line": {"states": [5, 97]}, "offensives": arrows}]}]);
    p
}

/// The group's plan orders as the units lane decides them (the recorded bed's argument shapes),
/// behind a batch the poster holds from the first hour the lane decides (60791070 or soon after).
#[allow(clippy::type_complexity)]
fn poland_plan_stream(
    arrow_98: GameHour,
    arrow_gone: GameHour,
) -> (
    BTreeMap<GameHour, Vec<Order>>,
    Vec<(GameHour, BTreeMap<String, crate::exec_core::Section>)>,
) {
    use super::tests::unit_order;
    let g = ["army_group:Army Group 1"];
    let mut stream = BTreeMap::new();
    stream.insert(
        60791070,
        vec![unit_order("busy", "hoi4_probe_order", json!({}), &[])],
    );
    // one order per object an hour (resolve_objects): the group's front, its arrow and its
    // execute are decided in three hours, as the lane sends them
    stream.insert(
        60791077,
        vec![unit_order(
            "u:60791077:front",
            "hoi4_army_front",
            json!({"army": "Army Group 1", "against": "POL", "own_states": [5, 763]}),
            &g,
        )],
    );
    stream.insert(
        60791078,
        vec![
            unit_order(
                "u:60791078:arrow98",
                "hoi4_army_offensive",
                json!({"army": "Army Group 1", "state_id": 98}),
                &g,
            ),
            unit_order(
                "u:60791078:merge",
                "hoi4_army_merge",
                json!({"source": "Army 3", "target": "Army 2"}),
                &["army:Army 3"],
            ),
        ],
    );
    stream.insert(
        60791079,
        vec![unit_order(
            "u:60791079:execute",
            "hoi4_army_plan",
            json!({"army": "Army Group 1", "execute": true}),
            &g,
        )],
    );
    stream.insert(
        60791080,
        vec![unit_order(
            "u:60791080:delete53",
            "hoi4_army_plan",
            json!({"army": "Army Group 1", "delete_order": 53}),
            &g,
        )],
    );
    let pics = (60791070..=60791130)
        .map(|h| {
            (
                h,
                sections_of(poland_plan_picture(h, arrow_98, arrow_gone), h),
            )
        })
        .collect();
    (stream, pics)
}

fn plan_runs(arrow_98: GameHour, arrow_gone: GameHour) -> (Script, Vec<(String, Delivery)>) {
    let (stream, pics) = poland_plan_stream(arrow_98, arrow_gone);
    let runs = schedules(10, 24, &[(0, 38), (0, 45), (1, 40), (2, 40)])
        .into_iter()
        .map(|(p, i)| {
            (
                format!("{}/{}", p.name(), i.name()),
                deliver(&stream, &pics, POLAND_SECTIONS, &p, &i, 48),
            )
        })
        .collect();
    (stream, runs)
}

/// A GROUP'S FRONT, ARROW, EXECUTE, AN ARROW'S REMOVAL AND A MERGE REACH THE GAME OR NOT BY THE
/// PICTURE, NEVER BY THE POSTER'S LOAD: decided behind a batch the poster holds 26..40 hours (a
/// full run's read at speed), past the plan kinds' day and the army kind's quarter day, they were
/// cut by age in the blocked schedules and posted in the free one. Now each is judged on the
/// plans read: kept while its group stands with divisions; dropped, named, when its effect shows
/// (the arrow to 98 drawn at 60791100, the arrow 53 gone at 60791104) before the poster is free.
#[test]
fn poland_beds_a_groups_plan_orders_reach_the_game_the_same_under_every_poster_schedule() {
    let (stream, runs) = plan_runs(60791100, 60791104);
    let v = compare(&stream, &runs);
    assert!(
        v.faults.is_empty(),
        "the schedule alone changed what reached the game: {:?}\n{}",
        v.faults,
        v.examples.join("\n")
    );
    assert!(
        v.reorders.is_empty(),
        "{:?}\n{}",
        v.reorders,
        v.examples.join("\n")
    );
    assert!(
        v.named.contains_key(
            "hoi4_army_offensive|picture:judged_at_post:satisfied:arrow_to_state_drawn"
        ),
        "{:?}",
        v.named
    );
    assert!(
        v.named
            .contains_key("hoi4_army_plan|picture:judged_at_post:satisfied:plan_order_absent"),
        "{:?}",
        v.named
    );
    // the picture never changes: every order reaches the game under every schedule, in one order
    let (stream, runs) = plan_runs(GameHour::MAX, GameHour::MAX);
    let v = compare(&stream, &runs);
    assert!(
        v.faults.is_empty() && v.named.is_empty() && v.reorders.is_empty(),
        "{v:?}"
    );
    for (name, d) in &runs {
        assert_eq!(d.reached.len(), 6, "{name}: {:?}", d.reached);
        let breaks = army_order_breaks(&stream, d);
        assert!(breaks.is_empty(), "{name}: {breaks:?}");
    }
}

/// THE STANDING OF EACH PLAN KIND on the plans read: gone without its formation or its divisions,
/// satisfied when its effect shows, held otherwise; a torn read is unread (held, never a drop).
#[test]
fn standing_judges_each_plan_kind_on_the_plans_read() {
    use super::tests::unit_order;
    let pic = |v: Value, err: Option<&str>| {
        let mut p = Picture {
            hour: 10,
            ..Default::default()
        };
        for (k, s) in sections_of(v, 10) {
            p.sections.insert(
                k,
                crate::exec_core::Section {
                    error: err.map(str::to_string),
                    ..s
                },
            );
        }
        p
    };
    let p = pic(poland_plan_picture(60791090, 60791100, 60791104), None);
    let g = ["army_group:Army Group 1"];
    let judge = |o: &Order, p: &Picture| standing(o, None, p);
    let arrow = |s: u64| {
        unit_order(
            "a",
            "hoi4_army_offensive",
            json!({"army": "Army Group 1", "state_id": s}),
            &g,
        )
    };
    assert!(matches!(judge(&arrow(98), &p), Standing::Holds(_)));
    assert!(
        matches!(judge(&arrow(87), &p), Standing::Drop("satisfied", ref r, _) if r == "arrow_to_state_drawn")
    );
    let del = |id: u64| {
        unit_order(
            "d",
            "hoi4_army_plan",
            json!({"army": "Army Group 1", "delete_order": id}),
            &g,
        )
    };
    assert!(matches!(judge(&del(53), &p), Standing::Holds(_)));
    assert!(
        matches!(judge(&del(54), &p), Standing::Drop("satisfied", ref r, _) if r == "plan_order_absent")
    );
    let exec = unit_order(
        "e",
        "hoi4_army_plan",
        json!({"army": "Army Group 1", "execute": true}),
        &g,
    );
    assert!(matches!(judge(&exec, &p), Standing::Holds(_)));
    let mut running = poland_plan_picture(60791090, 60791100, 60791104);
    running["armies"]["army_groups"][0]["plan"][0]["executing"] = json!(true);
    running["armies"]["army_groups"][0]["plan"][0]["offensives"][0]["executing"] = json!(true);
    assert!(
        matches!(judge(&exec, &pic(running, None)), Standing::Drop("satisfied", ref r, _) if r == "plan_executing")
    );
    let front = unit_order(
        "f",
        "hoi4_army_front",
        json!({"army": "Army 9", "against": "POL", "own_states": [5]}),
        &["army:Army 9"],
    );
    assert!(
        matches!(judge(&front, &p), Standing::Drop("gone", ref r, _) if r == "formation_absent")
    );
    let mut empty = poland_plan_picture(60791090, 60791100, 60791104);
    empty["armies"]["armies"][2]["divisions"] = json!([]);
    let fall = unit_order(
        "b",
        "hoi4_army_fallback",
        json!({"army": "Army 3", "states": [64]}),
        &["army:Army 3"],
    );
    assert!(matches!(judge(&fall, &p), Standing::Holds(_)));
    assert!(
        matches!(judge(&fall, &pic(empty, None)), Standing::Drop("gone", ref r, _) if r == "formation_empty"),
        "no offensive or line for an army with no division"
    );
    let merge = |src: &str| {
        unit_order(
            "m",
            "hoi4_army_merge",
            json!({"source": src, "target": "Army 2"}),
            &["army:x"],
        )
    };
    assert!(matches!(judge(&merge("Army 3"), &p), Standing::Holds(_)));
    assert!(
        matches!(judge(&merge("Army 7"), &p), Standing::Drop("gone", ref r, _) if r == "source_absent")
    );
    assert!(
        matches!(judge(&arrow(98), &pic(poland_plan_picture(60791090, 60791100, 60791104), Some("torn_read"))), Standing::Unread(ref r, _) if r == "armies")
    );
}

// ---- an old move narrowed by the lane's newer decision; a torn read never drops a batch ----

/// AN OLD MOVE NEVER LANDS AFTER THE LANE DECIDED OTHERWISE FOR SOME OF ITS DIVISIONS: Army 1's
/// move of three divisions (60791081) waits behind a batch the poster holds; at 60791084 the lane
/// moves one of them elsewhere. Under every schedule the game gets that division's newer move
/// and the old move for the other two only (in the free schedule the old move posted whole
/// before the newer one: the same end state). The old move's row names the newer decision.
#[test]
fn poland_beds_a_newer_move_for_some_divisions_narrows_the_waiting_move() {
    use super::tests::{poland_moves_1081, poland_picture, unit_order, POLAND_A1_MOVE};
    let mut stream = BTreeMap::new();
    stream.insert(
        60791080,
        vec![unit_order("busy", "hoi4_probe_order", json!({}), &[])],
    );
    stream.insert(
        60791081,
        poland_moves_1081().into_iter().take(1).collect::<Vec<_>>(),
    );
    let one = POLAND_A1_MOVE[2];
    stream.insert(60791084, vec![unit_order("u:60791084:one", "hoi4_army_move",
        json!({"army": "Army 1", "divisions": [one], "state_id": 7, "province_id": 3900, "hold": true}), &[&format!("division:{one}")])]);
    let pics: Vec<_> = (60791080..=60791100)
        .map(|h| (h, sections_of(poland_picture(false), h)))
        .collect();
    for (p, i) in schedules(6, 8, &[(0, 10)]) {
        let d = deliver(&stream, &pics, POLAND_SECTIONS, &p, &i, 24);
        let old = d
            .posted
            .get("u:60791081:262d8079969087e0")
            .unwrap_or_else(|| panic!("{}: the old move never posted", p.name()));
        let new = d
            .posted
            .get("u:60791084:one")
            .unwrap_or_else(|| panic!("{}: the newer move never posted", p.name()));
        let old_divs: Vec<&str> = old["divisions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let pos = |id: &str| d.reached.iter().position(|(x, _)| x == id).unwrap();
        if old_divs.contains(&one) {
            assert!(
                pos("u:60791081:262d8079969087e0") < pos("u:60791084:one"),
                "{}: the whole old move lands before the newer one",
                p.name()
            );
        } else {
            assert_eq!(old_divs, POLAND_A1_MOVE[..2], "{}", p.name());
        }
        assert_eq!(new["province_id"], json!(3900));
    }
}

/// ONE TORN READ NEVER DROPS A BATCH: the four structure orders (60791076) wait behind a batch;
/// the armies read is torn at the hour the poster is free (60791082). UNKNOWN counts against
/// posting them then: they are held, judged again on the next picture, and post at 60791083 when
/// the read is back. A read torn past the kinds' tolerance drops them as unknown, named.
#[test]
fn poland_beds_a_torn_armies_read_holds_the_waiting_orders_and_drops_none() {
    use super::tests::{poland_picture, poland_structure_1076, unit_order};
    let stream_of = || {
        let mut s = BTreeMap::new();
        s.insert(
            60791075,
            vec![unit_order("busy", "hoi4_probe_order", json!({}), &[])],
        );
        s.insert(60791076, poland_structure_1076());
        s
    };
    let torn = |from: GameHour,
                to: GameHour|
     -> Vec<(GameHour, BTreeMap<String, crate::exec_core::Section>)> {
        (60791075..=60791110)
            .map(|h| {
                let mut secs = sections_of(poland_picture(false), h);
                if (from..=to).contains(&h) {
                    secs.get_mut("armies").unwrap().error = Some("torn_read".into());
                }
                (h, secs)
            })
            .collect()
    };
    let want: BTreeSet<String> = poland_structure_1076().into_iter().map(|o| o.id).collect();
    // the poster is free from 60791082 (a block of 7 hours from the start)
    let poster = Schedule::Block(0, 7);
    let d = deliver(
        &stream_of(),
        &torn(60791082, 60791082),
        POLAND_SECTIONS,
        &poster,
        &Schedule::Free,
        24,
    );
    let got: BTreeMap<String, GameHour> = d
        .reached
        .iter()
        .filter(|(i, _)| want.contains(i))
        .cloned()
        .collect();
    assert_eq!(
        got.keys().cloned().collect::<BTreeSet<_>>(),
        want,
        "{:?}",
        d.fate
    );
    assert!(
        got.values().all(|h| *h == 60791083),
        "held at the torn hour, posted at the next: {got:?}"
    );
    // torn past the army kind's tolerance: dropped as unknown, by the picture, named
    let d = deliver(
        &stream_of(),
        &torn(60791079, 60791095),
        POLAND_SECTIONS,
        &poster,
        &Schedule::Free,
        24,
    );
    assert!(
        d.reached.iter().all(|(i, _)| !want.contains(i)),
        "{:?}",
        d.reached
    );
    for id in &want {
        assert!(
            why_not(&d, id)
                .starts_with("picture:judged_at_post:unknown:armies:unread_past_tolerance"),
            "{id}: {}",
            why_not(&d, id)
        );
    }
}

// ---- the batch's own schedule: when the lane's orders reach the game when an order of the batch waits for the
// input controller (a screen-driven order holds it). Virtual time: each call advances the clock by its recorded ms.
thread_local! {
    static VCLOCK: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
    static FLUSHED: RefCell<Vec<(f64, usize)>> = const { RefCell::new(Vec::new()) };
}

fn vflush(posts: &[Value]) -> Result<Vec<Value>> {
    FLUSHED.with(|f| {
        f.borrow_mut()
            .push((VCLOCK.with(std::cell::Cell::get), posts.len()))
    });
    Ok(posts
        .iter()
        .map(|_| json!({"posted": 1, "stage": "executed"}))
        .collect())
}

/// Runs `batch` (tool, args, virtual ms on the input controller, virtual ms on the lane) through hoi4_orders with
/// `lane_tools` taken by the lane: the flushes (virtual time, posts) and the order the tools ran in.
fn run_batch(
    batch: &[(&str, Value, f64, f64)],
    lane_tools: &[&str],
) -> (Vec<(f64, usize)>, Vec<String>, Value) {
    VCLOCK.with(|c| c.set(0.0));
    FLUSHED.with(|f| f.borrow_mut().clear());
    let rid = format!("vb{}", lane_tools.len());
    let orders: Vec<Value> = batch
        .iter()
        .enumerate()
        .map(|(i, (t, a, _, _))| json!({"id": format!("o{i}"), "tool": t, "args": a}))
        .collect();
    let args = json!({"lease_token": "l", "request_id": rid, "orders": orders});
    let ran = RefCell::new(Vec::new());
    let on_lane = |t: &str| lane_tools.contains(&t);
    let call = |t: &str, a: &Value| -> Result<Value> {
        let row = batch
            .iter()
            .find(|(bt, ba, _, _)| {
                *bt == t && ba.as_object().unwrap().iter().all(|(k, v)| a[k] == *v)
            })
            .unwrap();
        VCLOCK.with(|c| c.set(c.get() + if on_lane(t) { row.3 } else { row.2 }));
        ran.borrow_mut().push(format!(
            "{t}:{}",
            a["army"].as_str().or(a["template"].as_str()).unwrap_or("")
        ));
        crate::image::collect_post(json!({"op": t}));
        Ok(json!({"status": "Verified"}))
    };
    let lane = |t: &str, _: &Value| on_lane(t);
    let out =
        crate::image_route::orders_on_lanes(args.as_object().unwrap(), &call, &lane, Some(vflush))
            .unwrap();
    (FLUSHED.with(|f| f.borrow().clone()), ran.into_inner(), out)
}

/// A slow screen-driven order in a batch (it waits 8 s for the input controller) does not delay the lane orders'
/// post: they run first and post together; the order of the same army as the slow one stays behind it; the
/// answer's rows keep the batch's order.
#[test]
fn a_slow_screen_order_in_a_batch_never_delays_the_lane_orders_post() {
    let batch = [
        (
            "hoi4_army_front",
            json!({"army": "A", "province_ids": [1]}),
            8001.0,
            8001.0,
        ),
        (
            "hoi4_army_move",
            json!({"army": "A", "province_id": 5}),
            6.0,
            6.0,
        ),
        (
            "hoi4_research_start",
            json!({"slot": 1, "technology": "t"}),
            1.0,
            1.0,
        ),
        (
            "hoi4_army_move",
            json!({"army": "B", "province_id": 7}),
            6.0,
            6.0,
        ),
    ];
    let lane = ["hoi4_army_move", "hoi4_research_start"];
    let (flushes, ran, out) = run_batch(&batch, &lane);
    // the lane's two orders posted at 7 ms (virtual), the slow one and its army's move after it
    assert_eq!(flushes, vec![(7.0, 2), (8014.0, 2)], "{ran:?}");
    assert_eq!(
        ran,
        vec![
            "hoi4_research_start:",
            "hoi4_army_move:B",
            "hoi4_army_front:A",
            "hoi4_army_move:A"
        ]
    );
    let rows: Vec<&str> = out["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(rows, vec!["o0", "o1", "o2", "o3"]);
    assert_eq!(out["module_batch"]["apart"], 2);
    // before: one pass, every post at the end behind the slow order
    let (before, _, _) = run_batch(&batch, &[]);
    assert_eq!(before, vec![(8014.0, 4)]);
}

/// The recorded batch (a war's [order_batch] of 15 orders, 8,735 ms, the module 17 ms): a train order waited
/// 8,001 ms for the input controller (input_busy) ahead of 14 lane orders. Before: the lane's posts reached the game
/// at 8,0xx ms; with the train on the lane (its module post, 2 ms as a recorded lane create) they reach it at the
/// lane orders' own time; a train the lane cannot take runs apart and delays none of them.
#[test]
fn the_recorded_batch_posts_its_lane_orders_without_the_trains_input_wait() {
    let mut batch = vec![(
        "hoi4_train",
        json!({"template": "Infantry", "count": 2, "deploy_state_id": 64}),
        8001.0,
        2.0,
    )];
    batch.push(("hoi4_decision_take", json!({"decision": "d"}), 59.0, 59.0));
    for i in 0..4 {
        batch.push(("hoi4_research_start", json!({"slot": i}), 1.0, 1.0));
    }
    for i in 0..6 {
        batch.push((
            "hoi4_construction_add",
            json!({"state_id": 50 + i}),
            0.0,
            0.0,
        ));
    }
    for i in 0..2 {
        batch.push(("hoi4_production_set", json!({"line": i}), 0.0, 0.0));
    }
    batch.push((
        "hoi4_army_move",
        json!({"army": "B", "province_id": 7}),
        6.0,
        6.0,
    ));
    assert_eq!(batch.len(), 15);
    let lane_before = [
        "hoi4_decision_take",
        "hoi4_research_start",
        "hoi4_construction_add",
        "hoi4_production_set",
        "hoi4_army_move",
    ];
    let (old, _, _) = run_batch(&batch, &[]);
    let (apart, _, _) = run_batch(&batch, &lane_before);
    let mut lane_after = lane_before.to_vec();
    lane_after.push("hoi4_train");
    let (after, _, _) = run_batch(&batch, &lane_after);
    eprintln!(
        "BATCH lane post ms: before {:.0}, train apart {:.0}, train on the lane {:.0}",
        old[0].0, apart[0].0, after[0].0
    );
    assert_eq!(old, vec![(8070.0, 15)]);
    assert_eq!(apart, vec![(69.0, 14), (8070.0, 1)]);
    assert_eq!(after, vec![(71.0, 15)]);
}
