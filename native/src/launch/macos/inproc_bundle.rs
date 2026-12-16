//! The picture's hourly module reads in one main-thread job (`{"op":"bundle"}`, inproc/core/mainjob.h).
//!
//! Each module read that runs on the game's main thread waits for the main thread's next turn: about a frame (15 to 50
//! ms at speed) against 0.3 to 5 ms of reading. A picture asked the armies, the intelligence rows, surrender progress
//! and the decisions one after another, one wait each. At the start of every picture this asks the module for the
//! reads the previous pictures asked, in ONE request that the module runs as one main-thread job, and keeps the
//! answers. The reads of the picture then go through the channel as before; a read the kept answers cover is answered
//! from them (`"bundled":true`) instead of waiting for a frame of its own. Everything else goes to the module as before.
//!
//! What a kept answer may answer: a request of the same kind (the armies request exactly as sent: tracker epoch and
//! generation; intel and surrender when every asked id is among the kept rows; the decisions read), while no module
//! request that may change the game was made since (`inproc::writes`), and for at most `KEEP_WALL` (the armies
//! read's own reuse bound): a paused game keeps its hour while the player's own input may change it.
use super::inproc::{self, Channel};
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The longest wall time a kept answer answers (the armies read's reuse bound, inproc_armies::REUSE_WALL).
pub(super) const KEEP_WALL: Duration = Duration::from_millis(400);
/// Intel and surrender ids are asked again when any of the last this many pictures asked them (the intel war rule
/// reads a front row at least every 6 game hours; a row asked once in that span stays in the bundle).
const ID_WINDOWS: usize = 6;

/// What the pictures asked of the module (reads that went to the module alone or were answered from the bundle).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Asked {
    pub armies: bool,
    pub decisions: bool,
    pub targets: BTreeSet<i64>,
    pub tags: BTreeSet<i64>,
}

/// The kept answers of one bundle.
#[derive(Clone, Debug, Default)]
pub(super) struct Kept {
    pub writes: u64,
    pub armies: Option<(Value, Value)>,
    pub decisions: Option<Value>,
    pub intel_player: Option<i64>,
    pub intel: HashMap<i64, Value>,
    pub surrender_head: Option<(i64, Value)>,
    pub surrender: HashMap<i64, Value>,
}

/// When a kept decisions answer still holds (pure data): the game day, the module writes made by this process, and
/// the counter of the picture's alerts section. The game re-judges decisions on its daily tick (cost, political power,
/// dates, focus completions); a decision of ours is a write; an event or a war that makes one available or takes one
/// away raises or clears a top-bar alert (the decisions alert among them), which moves the alerts counter.
pub(super) type DecisionsKey = (i32, u64, u64);

struct State {
    kept: Option<(Instant, Kept)>,
    /// The last decisions answer and the key it holds for (judging every decision's triggers costs the game's main
    /// thread 4 to 22 ms a read).
    decisions: Option<(DecisionsKey, Value)>,
    now: Asked,
    past: VecDeque<Asked>,
    served: u32,
    alone: u32,
}

static STATE: Mutex<State> = Mutex::new(State {
    kept: None,
    decisions: None,
    now: Asked {
        armies: false,
        decisions: false,
        targets: BTreeSet::new(),
        tags: BTreeSet::new(),
    },
    past: VecDeque::new(),
    served: 0,
    alone: 0,
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|p| p.into_inner())
}

fn ids(s: &str) -> Option<Vec<i64>> {
    s.split(',')
        .map(|x| x.trim().parse::<i64>().ok().filter(|v| *v > 0))
        .collect()
}

fn join(set: &BTreeSet<i64>) -> String {
    set.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// Pure: the kind of a module read the bundle can carry, and the ids it names.
fn kind(req: &Value) -> Option<(&'static str, Vec<i64>)> {
    match req["op"].as_str()? {
        "armies" => Some(("armies", vec![])),
        "decisions" if req.as_object().is_some_and(|o| o.len() == 1) => Some(("decisions", vec![])),
        "intel" => match (req["targets"].as_str(), req["target"].as_i64()) {
            (Some(t), None) => Some(("intel", ids(t)?)),
            (None, Some(t)) if t > 0 => Some(("intel1", vec![t])),
            _ => None,
        },
        "surrender" => Some(("surrender", ids(req["tags"].as_str()?)?)),
        _ => None,
    }
}

/// Pure: note one read the picture asked in `asked`.
pub(super) fn note(asked: &mut Asked, req: &Value) {
    match kind(req) {
        Some(("armies", _)) => asked.armies = true,
        Some(("decisions", _)) => asked.decisions = true,
        Some(("intel" | "intel1", v)) => asked.targets.extend(v),
        Some(("surrender", v)) => asked.tags.extend(v),
        _ => {}
    }
}

/// Pure: the bundle request for what the last picture (`last`) and the ones before (`past`, newest first) asked:
/// the armies and decisions reads when the last picture asked them, the intel and surrender ids any of the last
/// `ID_WINDOWS` pictures asked; `armies_req` is the armies read the tracker would send now. None below two parts
/// (one read gains nothing from a bundle).
pub(super) fn plan(last: &Asked, past: &[Asked], armies_req: Option<&Value>) -> Option<Value> {
    let mut req = json!({"op": "bundle"});
    let mut parts = 0;
    if last.armies {
        if let Some(a) = armies_req {
            req["armies"] = json!(1);
            if let (Some(e), Some(s)) = (a["epoch"].as_str(), a["since"].as_u64()) {
                req["epoch"] = json!(e);
                req["since"] = json!(s);
            }
            parts += 1;
        }
    }
    let window = std::iter::once(last).chain(past.iter().take(ID_WINDOWS - 1));
    let (mut targets, mut tags) = (BTreeSet::new(), BTreeSet::new());
    for a in window {
        targets.extend(a.targets.iter().copied());
        tags.extend(a.tags.iter().copied());
    }
    // the module serves 64 ids a part
    if !targets.is_empty() && targets.len() <= 64 {
        req["targets"] = json!(join(&targets));
        parts += 1;
    }
    if !tags.is_empty() && tags.len() <= 64 {
        req["tags"] = json!(join(&tags));
        parts += 1;
    }
    if last.decisions {
        req["decisions"] = json!(1);
        parts += 1;
    }
    (parts >= 2).then_some(req)
}

/// Pure: the kept answers from the module's bundle reply (`armies_req`: the armies request the bundle carried).
pub(super) fn keep(reply: &Value, armies_req: Option<&Value>, writes: u64) -> Kept {
    let mut k = Kept {
        writes,
        ..Kept::default()
    };
    if reply["ok"] != json!(true) {
        return k;
    }
    let part = |name: &str| -> Option<&Value> {
        let p = &reply["parts"][name];
        (p["ok"] == json!(true)).then_some(p)
    };
    if let (Some(p), Some(req)) = (part("armies"), armies_req) {
        k.armies = Some((req.clone(), p.clone()));
    }
    if let Some(p) = part("decisions") {
        k.decisions = Some(p.clone());
    }
    if let Some(p) = part("intel") {
        k.intel_player = p["player_tag_id"].as_i64();
        for row in p["rows"].as_array().into_iter().flatten() {
            if let Some(t) = row["target"].as_i64() {
                k.intel.insert(t, row.clone());
            }
        }
    }
    if let Some(p) = part("surrender") {
        if let Some(pt) = p["player_tag_id"].as_i64() {
            k.surrender_head = Some((pt, p["player"].clone()));
        }
        for row in p["countries"].as_array().into_iter().flatten() {
            if let Some(t) = row["tag_id"].as_i64() {
                k.surrender.insert(t, row.clone());
            }
        }
    }
    k
}

fn answer(op: &str, body: &Value) -> Value {
    let mut o: Map<String, Value> = body.as_object().cloned().unwrap_or_default();
    o.insert("v".into(), json!(1));
    o.insert("op".into(), json!(op));
    o.insert("ok".into(), json!(true));
    o.insert("bundled".into(), json!(true));
    Value::Object(o)
}

/// Pure: the module's answer to `req` from the kept answers, when they cover it (None: ask the module).
pub(super) fn answer_from(k: &Kept, req: &Value) -> Option<Value> {
    let (what, want) = kind(req)?;
    match what {
        "armies" => k
            .armies
            .as_ref()
            .filter(|(r, _)| r == req)
            .map(|(_, a)| answer("armies", a)),
        "decisions" => k.decisions.as_ref().map(|a| answer("decisions", a)),
        "intel" | "intel1" => {
            let player = k.intel_player?;
            let rows: Vec<Value> = want
                .iter()
                .map(|t| k.intel.get(t).cloned())
                .collect::<Option<_>>()?;
            if what == "intel1" {
                let mut one = rows.into_iter().next()?;
                one["player_tag_id"] = json!(player);
                return Some(answer("intel", &one));
            }
            Some(answer(
                "intel",
                &json!({"player_tag_id": player, "rows": rows}),
            ))
        }
        "surrender" => {
            let (player_tag, player) = k.surrender_head.clone()?;
            let rows: Vec<Value> = want
                .iter()
                .map(|t| k.surrender.get(t).cloned())
                .collect::<Option<_>>()?;
            Some(answer(
                "surrender",
                &json!({"player_tag_id": player_tag, "player": player, "countries": rows}),
            ))
        }
        _ => None,
    }
}

/// Channel::call, before a read goes to the module: the kept answer when it covers the read, else None (the read is
/// noted for the next picture's bundle and goes to the module).
pub(super) fn serve(req: &Value) -> Option<Value> {
    kind(req)?;
    let writes = inproc::writes();
    let key = decisions_key(None, writes);
    serve_in(&mut state(), req, writes, key)
}

/// The decisions key of now (`hour`: the picture's hour, else the newest image's); None before the first image.
fn decisions_key(hour: Option<i32>, writes: u64) -> Option<DecisionsKey> {
    let store = crate::image::store();
    let hour = hour.or_else(|| store.hour())?;
    let alerts = store.section("alerts").map_or(0, |s| s.counter);
    Some((hour.div_euclid(24), writes, alerts))
}

/// Channel::call, after a read the module answered alone: a decisions answer is kept for its key.
pub(super) fn answered(req: &Value, reply: &Value) {
    if matches!(kind(req), Some(("decisions", _))) && reply["ok"] == json!(true) {
        let writes = inproc::writes();
        if let Some(key) = decisions_key(None, writes) {
            state().decisions = Some((key, reply.clone()));
        }
    }
}

fn serve_in(st: &mut State, req: &Value, writes: u64, key: Option<DecisionsKey>) -> Option<Value> {
    note(&mut st.now, req);
    let decisions = matches!(kind(req), Some(("decisions", _)));
    if decisions {
        if let (Some(key), Some((k, v))) = (key, st.decisions.as_ref()) {
            if *k == key {
                st.served += 1;
                let mut v = v.clone();
                v["bundled"] = json!(true);
                return Some(v);
            }
        }
    }
    let got = st
        .kept
        .as_ref()
        .filter(|(at, k)| at.elapsed() <= KEEP_WALL && k.writes == writes)
        .and_then(|(_, k)| answer_from(k, req));
    if let (true, Some(v), Some(key)) = (decisions, got.as_ref(), key) {
        st.decisions = Some((key, v.clone()));
    }
    if got.is_some() {
        st.served += 1;
    } else {
        st.alone += 1;
    }
    got
}

/// The picture hook (image::set_picture_hook): at the start of every picture, the reads the last pictures asked in
/// one module request. Never fails the picture: without a module, a bundle op or two parts, the reads go alone.
pub(super) fn prefetch(hour: Option<i32>) {
    let began = Instant::now();
    // decisions still held by their key are not judged again in the main thread (key read before the state lock)
    let key = decisions_key(hour, inproc::writes());
    let (last, past, served, alone, held) = {
        let mut st = state();
        let mut last = std::mem::take(&mut st.now);
        let held = key.is_some() && st.decisions.as_ref().map(|d| d.0) == key;
        last.decisions = last.decisions && !held;
        let past: Vec<Asked> = st.past.iter().cloned().collect();
        st.past.push_front(last.clone());
        st.past.truncate(ID_WINDOWS);
        st.kept = None;
        let counts = (st.served, st.alone);
        st.served = 0;
        st.alone = 0;
        (last, past, counts.0, counts.1, held)
    };
    if inproc::os_unavailable().is_some() {
        return;
    }
    let Some(mut ch) = Channel::connect() else {
        return;
    };
    if ch.hello["bundle"].as_bool() != Some(true) {
        return;
    }
    let armies_req =
        (ch.hello["armies_read"].as_bool() == Some(true)).then(super::inproc_armies::next_request);
    let Some(req) = plan(&last, &past, armies_req.as_ref()) else {
        return;
    };
    let writes = inproc::writes();
    let reply = match ch.call_raw(req.clone()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!(
                "[bundle] {}",
                json!({"hour": hour, "error": e.code, "reason": e.message})
            );
            return;
        }
    };
    let carried = req.get("armies").and(armies_req.as_ref());
    let kept = keep(&reply, carried, writes);
    let parts: Vec<String> = reply["parts"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    if v["ok"] == json!(true) {
                        k.clone()
                    } else {
                        format!("{k}:refused")
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    eprintln!(
        "[bundle] {}",
        json!({"hour": hour, "ms": (began.elapsed().as_secs_f64() * 10000.0).round() / 10.0,
            "parts": parts, "jobs": reply["jobs"], "main_ms": reply["main_ms"], "gather_ms": reply["gather_ms"],
            "last_picture": {"served": served, "alone": alone}, "decisions_held": held, "ok": reply["ok"], "reason": reply["error"],
            // the module's worker bundle made ahead at the new hour: answered from it (true) or by a main-thread job
            // now, and its counters (made, served, missed for another request, dropped by a write, skipped)
            "prefetch": reply["prefetch"]})
    );
    state().kept = Some((Instant::now(), kept));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply() -> Value {
        json!({"v":1,"op":"bundle","ok":true,"jobs":1,"queued":4,"main_ms":6.1,"gather_ms":0.4,"parts":{
            "armies":{"ok":true,"epoch":"5f2a","gen":3,"full":false,"player_tag_id":7,"divisions":[],"groups":[],"gone":[]},
            "intel":{"ok":true,"player_tag_id":7,"rows":[
                {"target":25,"army_estimate":{"has_intel":true,"lo":10,"hi":14},"intel_level":[1,2,3,4]},
                {"target":31,"army_estimate":{"has_intel":false,"lo":0,"hi":0},"intel_level":[0,0,0,0]}]},
            "surrender":{"ok":true,"player_tag_id":7,"player":{"progress":0,"limit":80000},"countries":[
                {"tag_id":25,"live":true,"progress":13940,"limit":80000}]},
            "decisions":{"ok":true,"player_tag_id":7,"decisions":[{"key":"k","enabled":true}]}}})
    }

    #[test]
    fn a_bundle_carries_what_the_last_pictures_asked_and_needs_two_parts() {
        let mut last = Asked::default();
        note(&mut last, &json!({"op":"armies","epoch":"5f2a","since":2}));
        note(&mut last, &json!({"op":"decisions"}));
        note(&mut last, &json!({"op":"intel","targets":"31,25"}));
        let mut older = Asked::default();
        note(&mut older, &json!({"op":"surrender","tags":"25"}));
        note(&mut older, &json!({"op":"intel","target":40}));
        let a = json!({"op":"armies","epoch":"5f2a","since":2});
        let req = plan(&last, &[older.clone()], Some(&a)).unwrap();
        assert_eq!(
            req,
            json!({"op":"bundle","armies":1,"epoch":"5f2a","since":2,"targets":"25,31,40","tags":"25","decisions":1})
        );
        // ids older than the window are dropped
        let past: Vec<Asked> = std::iter::repeat_n(Asked::default(), ID_WINDOWS - 1)
            .chain([older])
            .collect();
        assert_eq!(plan(&last, &past, Some(&a)).unwrap()["tags"], Value::Null);
        // one read alone is no bundle; the first full armies read carries no tracker
        let mut one = Asked::default();
        note(&mut one, &json!({"op":"decisions"}));
        assert_eq!(plan(&one, &[], None), None);
        one.armies = true;
        assert_eq!(
            plan(&one, &[], Some(&json!({"op":"armies"}))).unwrap(),
            json!({"op":"bundle","armies":1,"decisions":1})
        );
        // posts and other reads are never noted
        let mut none = Asked::default();
        note(&mut none, &json!({"op":"post2","cmd":"orders.execute"}));
        note(&mut none, &json!({"op":"decisions","extra":1}));
        assert_eq!(none, Asked::default());
    }

    #[test]
    fn kept_answers_answer_only_what_they_cover_in_the_reads_own_shape() {
        let a = json!({"op":"armies","epoch":"5f2a","since":2});
        let k = keep(&reply(), Some(&a), 9);
        let got = answer_from(&k, &a).unwrap();
        assert_eq!(
            (
                got["op"].clone(),
                got["gen"].clone(),
                got["bundled"].clone()
            ),
            (json!("armies"), json!(3), json!(true))
        );
        // another tracker generation is asked of the module
        assert_eq!(
            answer_from(&k, &json!({"op":"armies","epoch":"5f2a","since":3})),
            None
        );
        let i = answer_from(&k, &json!({"op":"intel","targets":"31"})).unwrap();
        assert_eq!(i["rows"].as_array().unwrap().len(), 1);
        assert_eq!(
            (i["player_tag_id"].clone(), i["rows"][0]["target"].clone()),
            (json!(7), json!(31))
        );
        let one = answer_from(&k, &json!({"op":"intel","target":25})).unwrap();
        assert_eq!(
            (
                one["target"].clone(),
                one["army_estimate"]["hi"].clone(),
                one["player_tag_id"].clone()
            ),
            (json!(25), json!(14), json!(7))
        );
        // a target the bundle did not read goes to the module
        assert_eq!(
            answer_from(&k, &json!({"op":"intel","targets":"25,99"})),
            None
        );
        let s = answer_from(&k, &json!({"op":"surrender","tags":"25"})).unwrap();
        assert_eq!(
            (
                s["countries"][0]["progress"].clone(),
                s["player"]["limit"].clone()
            ),
            (json!(13940), json!(80000))
        );
        assert_eq!(
            answer_from(&k, &json!({"op":"surrender","tags":"26"})),
            None
        );
        assert_eq!(
            answer_from(&k, &json!({"op":"decisions"})).unwrap()["decisions"][0]["key"],
            json!("k")
        );
        // a refused part keeps nothing
        let mut r = reply();
        r["parts"]["decisions"] =
            json!({"ok":false,"reason":"the part does not fit the bundle's answer"});
        assert_eq!(
            answer_from(&keep(&r, Some(&a), 9), &json!({"op":"decisions"})),
            None
        );
        assert_eq!(
            answer_from(&keep(&json!({"ok":false}), Some(&a), 9), &a),
            None
        );
    }

    #[test]
    fn a_write_or_age_ends_what_the_kept_answers_may_answer() {
        let a = json!({"op":"armies","epoch":"5f2a","since":2});
        let mut st = State {
            kept: None,
            decisions: None,
            now: Asked::default(),
            past: VecDeque::new(),
            served: 0,
            alone: 0,
        };
        st.kept = Some((Instant::now(), keep(&reply(), Some(&a), 4)));
        assert!(serve_in(&mut st, &json!({"op":"decisions"}), 4, None).is_some());
        assert!(
            serve_in(&mut st, &json!({"op":"decisions"}), 5, None).is_none(),
            "a module write since the bundle: asked again"
        );
        st.kept.as_mut().unwrap().0 = Instant::now() - KEEP_WALL - Duration::from_millis(1);
        assert!(
            serve_in(&mut st, &json!({"op":"decisions"}), 4, None).is_none(),
            "older than the keep bound: asked again"
        );
        // every bundle-able read is noted for the next picture's bundle, and counted
        assert!(st.now.decisions);
        assert_eq!((st.served, st.alone), (1, 2));
    }

    #[test]
    fn decisions_are_held_for_their_day_writes_and_alerts() {
        let a = json!({"op":"armies","epoch":"5f2a","since":2});
        let mut st = State {
            kept: None,
            decisions: None,
            now: Asked::default(),
            past: VecDeque::new(),
            served: 0,
            alone: 0,
        };
        st.kept = Some((Instant::now(), keep(&reply(), Some(&a), 4)));
        let d = json!({"op":"decisions"});
        // the bundle's answer is taken and held for the key it was served under
        assert!(serve_in(&mut st, &d, 4, Some((10, 4, 7))).is_some());
        st.kept = None;
        let held =
            serve_in(&mut st, &d, 4, Some((10, 4, 7))).expect("held past the bundle's wall bound");
        assert_eq!(held["decisions"][0]["key"], json!("k"));
        assert_eq!(held["bundled"], json!(true));
        assert!(
            serve_in(&mut st, &d, 4, Some((11, 4, 7))).is_none(),
            "a new game day: judged again"
        );
        assert!(
            serve_in(&mut st, &d, 5, Some((10, 5, 7))).is_none(),
            "a write of ours: judged again"
        );
        assert!(
            serve_in(&mut st, &d, 4, Some((10, 4, 8))).is_none(),
            "an alert rose or cleared: judged again"
        );
        assert!(
            serve_in(&mut st, &d, 4, None).is_none(),
            "no image yet: never held"
        );
    }
}
