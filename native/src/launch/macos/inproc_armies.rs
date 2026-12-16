//! bridge c9 slice 4: the player's own armies as one structure through the in-process module (`armies` read,
//! inproc/core/armies.h). One main-thread read between two frames gives every own division (id, army, province,
//! strength and organisation with their maxima, template, the plan order holding it) and every own army and army
//! group (id, name, army group, commander, top plan orders). The module's change tracker numbers the reads: a caller
//! that sends the tracker's epoch and the last generation it saw gets only the rows changed since then and the ids
//! gone. Every answer carries `facts`: which structure each field comes from and which build verified it.
//!
//! Own data only: the module reads only the player's own division list and skips (and counts) any division or group
//! of another country; this side sends no country, refuses a reply whose rows do not look like own rows, and
//! starts over when the player changes. Used only under an explicit in-process backend (never under `auto`) until
//! BED-armies.md passes; the memory reads stay the fallback.
use super::inproc::{self, Channel, Mode};
use crate::error::{Error, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// The channel for the armies read: an explicit in-process backend and a module whose army facts resolved.
pub(super) fn route() -> Option<Channel> {
    if inproc::os_unavailable().is_some() {
        return None;
    }
    let ch = Channel::connect()?;
    read_allowed(inproc::mode(), &ch.hello).then_some(ch)
}

/// live probe 13+ (9 Dec, pure): the armies read is a read: it never depends on the order backend (under auto
/// hoi4_army_state was unavailable); only the module's own hello decides.
pub(super) fn read_allowed(_mode: Mode, hello: &Value) -> bool {
    hello["armies_read"].as_bool() == Some(true)
}

/// The module's request: every row, or the rows changed since `since` of tracker `epoch`.
pub(super) fn request(epoch: Option<&str>, since: Option<u64>) -> Value {
    let mut req = json!({"op":"armies"});
    if let (Some(e), Some(s)) = (epoch, since) {
        req["epoch"] = json!(e);
        req["since"] = json!(s);
    }
    req
}

fn valid_id(id: &str) -> bool {
    id.len() == 17
        && id.as_bytes()[8] == b':'
        && id
            .bytes()
            .enumerate()
            .all(|(i, b)| i == 8 || b.is_ascii_hexdigit())
}

/// The own armies as the module last answered, kept between calls.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Snapshot {
    pub epoch: String,
    pub gen: u64,
    pub player: i64,
    pub divisions: BTreeMap<String, Value>,
    pub groups: BTreeMap<String, Value>,
    pub facts: Value,
}

impl Snapshot {
    /// Fold one module answer in: a full answer replaces everything, a delta updates its rows and drops the gone ids.
    /// A reply of another player, or a delta for another epoch or an older generation, is refused (the caller asks
    /// again for every row).
    pub(super) fn apply(&mut self, reply: &Value) -> Result<()> {
        let bad = |why: &str| Error::new("inproc_refused", format!("armies read: {why}"));
        if reply["ok"].as_bool() != Some(true) {
            return Err(bad(reply["reason"]
                .as_str()
                .or(reply["error"].as_str())
                .unwrap_or("refused")));
        }
        // the armies read runs on the main thread each picture and states the session's type it read there
        crate::image_route::note_session(reply);
        let epoch = reply["epoch"].as_str().ok_or_else(|| bad("no epoch"))?;
        let gen = reply["gen"].as_u64().ok_or_else(|| bad("no generation"))?;
        let player = reply["player_tag_id"]
            .as_i64()
            .ok_or_else(|| bad("no player"))?;
        let full = reply["full"].as_bool().ok_or_else(|| bad("no full flag"))?;
        if reply["truncated"].as_bool() != Some(false) {
            return Err(bad("the module's lists were truncated"));
        }
        let rows = |k: &str| -> Result<Vec<(String, Value)>> {
            reply[k]
                .as_array()
                .ok_or_else(|| bad("rows missing"))?
                .iter()
                .map(|r| match r["id"].as_str() {
                    Some(id) if valid_id(id) => Ok((id.to_string(), r.clone())),
                    _ => Err(bad("a row without a game id")),
                })
                .collect()
        };
        let (divs, groups) = (rows("divisions")?, rows("groups")?);
        if !full && (epoch != self.epoch || player != self.player || gen < self.gen) {
            return Err(bad(
                "a delta for another tracker, player or an older generation",
            ));
        }
        // own data only, checked here too (round 3: PLAY and CAMPAIGN show the player's own armies, never another
        // country's): every division's army must be one of the player's own groups this answer or the kept structure
        // lists, and the module must say it filtered (its skipped counters present). A row under any other group is
        // another country's (or a stale address): the whole answer is refused, nothing of it kept.
        // live F18 (9 Dec): a wrong group handle gave all nine armies one id and the map kept one of them, so every
        // division landed in "Legion Condor II". Ids and addresses of an answer's groups must be distinct.
        let ids: std::collections::BTreeSet<&str> =
            groups.iter().map(|(id, _)| id.as_str()).collect();
        let addrs: std::collections::BTreeSet<&str> = groups
            .iter()
            .filter_map(|(_, g)| g["addr"].as_str())
            .collect();
        if ids.len() != groups.len() || addrs.len() != groups.len() {
            return Err(bad("two of the player's groups share an id or an address"));
        }
        if reply["skipped_foreign"].as_i64().is_none() {
            return Err(bad("the module did not report its own-rows filter"));
        }
        let known = |g: &str| {
            groups.iter().any(|(id, _)| id == g) || (!full && self.groups.contains_key(g))
        };
        if let Some((id, _)) = divs.iter().find(|(_, d)| match d["army"].as_str() {
            Some(g) => !known(g),
            None => !d["army"].is_null(),
        }) {
            return Err(bad(&format!(
                "division {id} names an army that is not one of the player's own groups"
            )));
        }
        if full {
            self.divisions.clear();
            self.groups.clear();
        } else {
            for g in reply["gone"].as_array().into_iter().flatten() {
                let id = g["id"].as_str().unwrap_or("");
                match g["kind"].as_str() {
                    Some("group") => self.groups.remove(id),
                    _ => self.divisions.remove(id),
                };
            }
        }
        self.divisions.extend(divs);
        self.groups.extend(groups);
        self.epoch = epoch.to_string();
        self.gen = gen;
        self.player = player;
        self.facts = reply["facts"].clone();
        Ok(())
    }

    /// A cheap sanity check before the read replaces the memory reads (live F18): with two or more armies (groups
    /// no other group names as its parent) and at least 10 divisions in armies, not every one of them in one army.
    pub(super) fn plausible(&self) -> bool {
        let parents: std::collections::BTreeSet<&str> = self
            .groups
            .values()
            .filter_map(|g| g["parent"].as_str())
            .collect();
        let armies = self
            .groups
            .keys()
            .filter(|id| !parents.contains(id.as_str()))
            .count();
        let held: Vec<&str> = self
            .divisions
            .values()
            .filter_map(|d| d["army"].as_str())
            .collect();
        let one = held.first().is_some_and(|a| held.iter().all(|h| h == a));
        !(armies >= 2 && held.len() >= 10 && one)
    }

    /// division id -> its army's address (0 = in no army), as `armies::membership` reads it
    pub(super) fn membership(&self) -> BTreeMap<String, u64> {
        let addr: BTreeMap<&str, u64> = self
            .groups
            .iter()
            .filter_map(|(id, g)| {
                let a = g["addr"].as_str()?.strip_prefix("0x")?;
                Some((id.as_str(), u64::from_str_radix(a, 16).ok()?))
            })
            .collect();
        self.divisions
            .iter()
            .map(|(id, d)| {
                let g = d["army"].as_str().and_then(|a| addr.get(a)).copied();
                (id.clone(), g.unwrap_or(0))
            })
            .collect()
    }

    /// division id -> its province (None while it has none), as `armies::division_provinces` reads it
    pub(super) fn provinces(&self) -> BTreeMap<String, Option<i32>> {
        self.divisions
            .iter()
            .map(|(id, d)| {
                let p = d["province"]
                    .as_i64()
                    .filter(|p| *p > 0)
                    .and_then(|p| i32::try_from(p).ok());
                (id.clone(), p)
            })
            .collect()
    }
}

static CACHE: Mutex<Option<Snapshot>> = Mutex::new(None);

/// The current own armies: a delta on the kept snapshot (a full read the first time, after a refusal or a restart).
pub(super) fn current(ch: &mut Channel) -> Result<Snapshot> {
    let mut cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    let mut snap = cache.take().unwrap_or_default();
    let req = if snap.epoch.is_empty() {
        request(None, None)
    } else {
        request(Some(&snap.epoch), Some(snap.gen))
    };
    let reply = ch.call_raw(req)?;
    if snap.apply(&reply).is_err() {
        snap = Snapshot::default();
        snap.apply(&ch.call_raw(request(None, None))?)?;
    }
    *cache = Some(snap.clone());
    Ok(snap)
}

/// The armies request `current` would send now (the kept tracker's epoch and generation, or every row): the
/// picture's bundle carries it (inproc_bundle.rs).
pub(super) fn next_request() -> Value {
    let cache = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    match cache.as_ref().filter(|s| !s.epoch.is_empty()) {
        Some(s) => request(Some(&s.epoch), Some(s.gen)),
        None => request(None, None),
    }
}

/// What `hoi4_armies` takes from the module when it is used: None (the memory reads run) without the route or on
/// any refusal.
pub(super) fn prefetch(hour: Option<i32>) -> Option<Snapshot> {
    if let Some(kept) = reuse(hour) {
        return Some(kept);
    }
    let mut ch = route()?;
    let writes = inproc::writes();
    let snap = current(&mut ch).ok().filter(Snapshot::plausible)?;
    if let Some(h) = hour {
        *READ_AT.lock().unwrap_or_else(|p| p.into_inner()) =
            Some((h, writes, std::time::Instant::now()));
    }
    Some(snap)
}

/// (game hour, module write count, wall time) of the last armies read that `prefetch` may reuse.
static READ_AT: Mutex<Option<(i32, u64, std::time::Instant)>> = Mutex::new(None);

/// The longest wall time a read is reused within its game hour: a paused game keeps its hour while the player's
/// own input (not counted as a module write) may move units.
const REUSE_WALL: std::time::Duration = std::time::Duration::from_millis(400);

/// The kept armies read when it is of this game hour, no module request since may have changed the game, and it
/// is younger than `REUSE_WALL`: the armies, divisions and reach reads of one picture share one main-thread read
/// (each read waits for a frame of the main thread: 29 ms median, 215 ms max live, against 1.8 ms of reading).
fn reuse(hour: Option<i32>) -> Option<Snapshot> {
    let h = hour?;
    let at = *READ_AT.lock().unwrap_or_else(|p| p.into_inner());
    let (kept_hour, kept_writes, when) = at?;
    if !reusable(kept_hour, kept_writes, when.elapsed(), h, inproc::writes()) {
        return None;
    }
    CACHE
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .filter(Snapshot::plausible)
}

/// Pure: whether a read of `kept_hour` after `kept_writes` module writes, `age` old, may answer at `hour` after `writes`.
pub(super) fn reusable(
    kept_hour: i32,
    kept_writes: u64,
    age: std::time::Duration,
    hour: i32,
    writes: u64,
) -> bool {
    kept_hour == hour && kept_writes == writes && age <= REUSE_WALL
}

/// `hoi4_army_state`: the module's answer itself (a delta when the caller names the epoch and generation it saw).
pub(super) fn state(epoch: Option<&str>, since: Option<u64>) -> Result<Value> {
    // live F37 (10 Dec, w18a days 3 and 6): the read answered capability_unavailable now and then: route() drops the
    // cause, and a channel busy with another call's post (the executor's) is a refusal like any other. Up to three
    // tries a quarter second apart; the last failure is returned with its own code and every try's cause.
    let mut causes: Vec<String> = Vec::new();
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        let got = (|| -> Result<Value> {
            if inproc::os_unavailable().is_some() {
                return Err(Error::new(
                    "capability_unavailable",
                    "no in-process module on this OS",
                ));
            }
            let mut ch = Channel::connect_checked()?;
            if !read_allowed(inproc::mode(), &ch.hello) {
                return Err(Error::new(
                    "capability_unavailable",
                    "the module's army facts did not resolve on this build (hello armies_read false)",
                ));
            }
            ch.call_raw(request(epoch, since))
        })();
        match got {
            Ok(reply) => return state_answer(reply, attempt, causes.as_slice()),
            Err(e) if transient(e.code) && attempt < 2 => {
                causes.push(format!("{}: {}", e.code, e.message))
            }
            Err(mut e) => {
                causes.push(format!("{}: {}", e.code, e.message));
                e.message = format!("{} (tries: {})", e.message, causes.join(" | "));
                return Err(e);
            }
        }
    }
    unreachable!()
}

/// live F37 (pure): a failure worth one more try inside the call (the channel busy, a broken connection, a timeout).
pub(super) fn transient(code: &str) -> bool {
    code.starts_with("inproc_queue")
        || matches!(code, "io_error" | "inproc_channel" | "inproc_hello_failed")
}

/// The armies section's input token (image::set_channel_token): a hash of the module's own-armies rows the
/// `hoi4_armies` body is built on (each group whole; each division's army, province, template and plan order), read
/// as `prefetch` reads it (the picture's bundle answer, a delta). Strength and organisation are left out: the body
/// shows neither, and in a war they move every hour. None without the module's read (the reader runs).
pub(super) fn token(hour: Option<i32>) -> Option<u64> {
    let snap = prefetch(hour)?;
    static KEY: Mutex<Option<(String, u64, i64, u64)>> = Mutex::new(None);
    let mut k = KEY.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((e, g, p, t)) = k.as_ref() {
        if *e == snap.epoch && *g == snap.gen && *p == snap.player {
            return Some(*t);
        }
    }
    let t = rows_key(&snap);
    *k = Some((snap.epoch.clone(), snap.gen, snap.player, t));
    Some(t)
}

/// province -> state of the running install (its history/states files, mods' included), noted by the armies reader.
static PROVINCE_STATES: std::sync::OnceLock<std::collections::HashMap<i32, i32>> =
    std::sync::OnceLock::new();
/// Note the install's province -> state map once (the armies reader's first run; unreadable files leave it unset).
pub(super) fn note_install(dir: &std::path::Path) {
    if PROVINCE_STATES.get().is_none() {
        if let Ok(m) = super::wars::province_states(dir) {
            let _ = PROVINCE_STATES.set(m);
        }
    }
}

/// The hash of the rows an armies body is built on (see `token`), with the install's states when noted.
pub(super) fn rows_key(s: &Snapshot) -> u64 {
    rows_key_with(s, PROVINCE_STATES.get())
}

/// Pure: the hash of the rows an armies body is built on. A division's place counts by its STATE when the map is
/// known: the body shows each army's states, main state and the unassigned divisions by state, never a province, so a
/// division stepping to the next province of the same state (every war hour, along every front) keeps the body.
pub(super) fn rows_key_with(
    s: &Snapshot,
    states: Option<&std::collections::HashMap<i32, i32>>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.player.hash(&mut h);
    for (id, g) in &s.groups {
        id.hash(&mut h);
        g.to_string().hash(&mut h);
    }
    for (id, d) in &s.divisions {
        id.hash(&mut h);
        for f in ["army", "template", "order"] {
            d[f].to_string().hash(&mut h);
        }
        let state = states.and_then(|m| {
            let p = i32::try_from(d["province"].as_i64()?).ok()?;
            m.get(&p).copied()
        });
        match state {
            Some(st) => ("state", st).hash(&mut h),
            None => d["province"].to_string().hash(&mut h),
        }
    }
    h.finish()
}

/// live F37 (pure): the memory reader's armies view standing in for the module's read: always a full answer (no
/// delta against a module generation), with the module's failure as its cause.
pub(super) fn fallback_answer(mut view: Value, cause: &Error) -> Value {
    view["full"] = json!(true);
    view["source"] = json!("memory reader (the in-process read failed; fallback)");
    view["fallback_cause"] = json!({"code": cause.code, "message": cause.message});
    view
}

/// D14 READ-SHAPE: `hoi4_army_state` through `state_answer` (the module's reply as recorded live in w18a, cut to one
/// division and one group; the reply itself is written by the module's C serializer, not callable here) and, for
/// `fallback`, `fallback_answer` over the hoi4_armies sample. `retried`: the answer of a second try (`tries`).
pub(super) fn shape_sample(retried: bool, fallback: Option<Value>) -> Value {
    if let Some(view) = fallback {
        let e = Error::new(
            "inproc_queue_wait",
            "the module's channel stayed busy for 3 s; nothing was sent (tries: inproc_queue_wait x3)",
        );
        return fallback_answer(view, &e);
    }
    let reply = json!({
        "ok": true, "op": "armies", "v": 1, "id": 4, "epoch": "5f2a", "gen": 1, "full": true,
        "player_tag_id": 7, "truncated": false, "skipped_foreign": 120, "skipped_type": 0,
        "divisions_total": 1, "groups_total": 1, "read_ms": 1.2, "main_ms": 0.4,
        "source": "module",
        "facts": {"ok": true, "layout": {"province": "+0x1f0"}, "scan": {"strength": "+0x418"}},
        "divisions": [{"army": "00000035:000004e6", "id": "00000033:00000001", "order": 14,
                       "organisation": [4606250, 4606250], "province": 6282,
                       "strength": [23220000, 23220000], "template": "Infanterie-Division"}],
        "groups": [{"addr": "0x7fd2a03348b0", "commander": "Günther von Kluge", "id": "00000035:000004e6",
                    "name": "Panzergruppe Nord", "orders": [14], "parent": null}],
        "gone": []
    });
    let causes = [
        "inproc_queue_wait: the module's channel stayed busy for 3 s; nothing was sent".to_string(),
    ];
    let (attempt, causes): (usize, &[String]) = if retried { (1, &causes) } else { (0, &[]) };
    state_answer(reply, attempt, causes).unwrap_or_else(|e| json!({"sample_error": e.message}))
}

fn state_answer(reply: Value, attempt: usize, causes: &[String]) -> Result<Value> {
    // the same checks as the kept snapshot (own-row shape, truncation), on a scratch copy
    let mut probe = Snapshot::default();
    let mut as_full = reply.clone();
    as_full["full"] = json!(true);
    probe.apply(&as_full)?;
    let mut out = reply;
    if let Some(o) = out.as_object_mut() {
        o.remove("ok");
    }
    out["source"] = json!(
        "in-process module: one read between two frames of the player's own divisions and groups"
    );
    if attempt > 0 {
        out["tries"] = json!({"count": attempt + 1, "causes": causes});
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(full: bool, gen: u64, divs: Value, groups: Value, gone: Value) -> Value {
        json!({"ok":true,"epoch":"abc","gen":gen,"full":full,"player_tag_id":7,"truncated":false,"facts":{"ok":true},"skipped_foreign":0,
               "divisions":divs,"groups":groups,"gone":gone})
    }

    #[test]
    fn the_armies_token_moves_with_a_division_s_province_never_with_its_strength() {
        let g = json!([{"id":"00000010:00000002","addr":"0x7f0000001000","name":"A"}]);
        let snap = |prov: i64, org: i64| {
            let mut s = Snapshot::default();
            s.apply(&reply(
                true,
                1,
                json!([{"id":"00000020:00000065","army":"00000010:00000002","province":prov,
                        "strength":[90,100],"organisation":[org,60],"template":"T","order":3}]),
                g.clone(),
                json!([]),
            ))
            .unwrap();
            s
        };
        let base = rows_key(&snap(6521, 60));
        assert_eq!(
            rows_key(&snap(6521, 12)),
            base,
            "organisation is not in the armies body"
        );
        assert_ne!(
            rows_key_with(&snap(6522, 60), None),
            rows_key_with(&snap(6521, 60), None),
            "without the map a move counts"
        );
        let states: std::collections::HashMap<i32, i32> =
            [(6521, 64), (6522, 64), (6523, 65)].into_iter().collect();
        let at = |p| rows_key_with(&snap(p, 60), Some(&states));
        assert_eq!(
            at(6522),
            at(6521),
            "a step inside the same state keeps the body"
        );
        assert_ne!(
            at(6523),
            at(6521),
            "a division that changed state changes the body"
        );
        let _ = base;
    }

    #[test]
    fn a_full_read_then_deltas_keep_one_structure() {
        let mut s = Snapshot::default();
        s.apply(&reply(
            true,
            1,
            json!([{"id":"00000020:00000065","army":"00000010:00000002","province":6521},
                   {"id":"00000020:00000066","army":null,"province":-1}]),
            json!([{"id":"00000010:00000002","addr":"0x7f0000001000","name":"1. Armee"}]),
            json!([]),
        ))
        .unwrap();
        assert_eq!(s.divisions.len(), 2);
        assert_eq!(s.membership()["00000020:00000065"], 0x7f00_0000_1000);
        assert_eq!(s.membership()["00000020:00000066"], 0);
        assert_eq!(s.provinces()["00000020:00000065"], Some(6521));
        assert_eq!(s.provinces()["00000020:00000066"], None);
        // a delta: one division moved, one gone
        s.apply(&reply(
            false,
            2,
            json!([{"id":"00000020:00000065","army":"00000010:00000002","province":6522}]),
            json!([]),
            json!([{"id":"00000020:00000066","kind":"division"}]),
        ))
        .unwrap();
        assert_eq!(s.divisions.len(), 1);
        assert_eq!(s.groups.len(), 1);
        assert_eq!(s.provinces()["00000020:00000065"], Some(6522));
        assert_eq!(s.gen, 2);
    }

    #[test]
    fn a_reply_that_is_not_own_rows_or_not_this_tracker_is_refused() {
        let mut s = Snapshot::default();
        s.apply(&reply(true, 3, json!([]), json!([]), json!([])))
            .unwrap();
        // a delta of another player (the player changed, or a reply not meant for this session)
        let mut other = reply(false, 4, json!([]), json!([]), json!([]));
        other["player_tag_id"] = json!(9);
        assert!(s.apply(&other).is_err());
        // a delta of another epoch, or an older generation
        let mut e = reply(false, 4, json!([]), json!([]), json!([]));
        e["epoch"] = json!("def");
        assert!(s.apply(&e).is_err());
        assert!(s
            .apply(&reply(false, 2, json!([]), json!([]), json!([])))
            .is_err());
        // a row without the game's own id form (another reader's row, a name) is refused, nothing kept from it
        let before = s.clone();
        assert!(s
            .apply(&reply(
                true,
                5,
                json!([{"id":"GER infantry"}]),
                json!([]),
                json!([])
            ))
            .is_err());
        assert_eq!(s, before);
        // own data only (round 3): a division under a group the answer does not list as the player's is refused
        let mut foreign = reply(
            true,
            6,
            json!([{"id":"00000020:00000067","army":"00000010:00000003","province":1}]),
            json!([{"id":"00000010:00000002","addr":"0x7f0000001000","name":"1. Armee"}]),
            json!([]),
        );
        assert!(s.apply(&foreign).is_err());
        assert_eq!(s, before);
        // a module that does not report its filter is not trusted
        foreign["divisions"] = json!([]);
        foreign.as_object_mut().unwrap().remove("skipped_foreign");
        assert!(s.apply(&foreign).is_err());
        // truncated lists are never used
        let mut t = reply(true, 5, json!([]), json!([]), json!([]));
        t["truncated"] = json!(true);
        assert!(s.apply(&t).is_err());
        // the module's refusal names its reason
        let e = s
            .apply(&json!({"ok":false,"reason":"army facts unresolved on this build"}))
            .unwrap_err();
        assert!(e.message.contains("army facts unresolved"));
    }

    #[test]
    fn a_busy_channel_is_tried_again_and_a_missing_module_is_not() {
        // live F37 (10 Dec): capability_unavailable on days 3 and 6 with no cause
        assert!(transient("inproc_queue_wait"));
        assert!(transient("inproc_queue_full"));
        assert!(transient("inproc_channel"));
        assert!(!transient("capability_unavailable"));
        assert!(!transient("invalid_type"));
    }

    #[test]
    fn a_failed_module_read_answers_from_the_memory_reader_with_its_cause() {
        let e = Error::new("inproc_queue_wait", "busy");
        let v = fallback_answer(json!({"armies": []}), &e);
        assert_eq!(v["full"], json!(true));
        assert_eq!(v["fallback_cause"]["code"], json!("inproc_queue_wait"));
        assert!(v["source"].as_str().unwrap().contains("fallback"));
        assert_eq!(v["armies"], json!([]));
    }

    #[test]
    fn the_armies_read_works_in_every_backend() {
        let on = json!({"armies_read": true});
        for m in [Mode::Auto, Mode::InProcess, Mode::Gui] {
            assert!(read_allowed(m, &on));
            assert!(!read_allowed(m, &json!({})));
        }
    }

    #[test]
    fn groups_that_share_an_id_or_every_division_in_one_army_are_not_used() {
        // live F18 (9 Dec, w8/a1_army_state.json): nine groups all "0351b5c0:00000001", 164 divisions under it
        let mut s = Snapshot::default();
        let same = json!([{"id":"0351b5c0:00000001","addr":"0x7fd0c9d543d0","name":"Panzergruppe Nord"},
                          {"id":"0351b5c0:00000001","addr":"0x7fd137186ef0","name":"Armee Pommern"}]);
        assert!(s
            .apply(&reply(true, 1, json!([]), same, json!([])))
            .is_err());
        // distinct groups, but every division in one of two armies: the memory reads decide
        let divs: Vec<Value> = (0..12)
            .map(|i| json!({"id":format!("00000020:{i:08x}"),"army":"00000010:00000001","province":1}))
            .collect();
        let groups = json!([{"id":"00000010:00000001","addr":"0x7f0000001000","name":"A"},
                            {"id":"00000010:00000002","addr":"0x7f0000002000","name":"B"}]);
        s.apply(&reply(true, 2, json!(divs), groups.clone(), json!([])))
            .unwrap();
        assert!(!s.plausible());
        let mut spread = divs.clone();
        spread[0]["army"] = json!("00000010:00000002");
        s.apply(&reply(true, 3, json!(spread), groups, json!([])))
            .unwrap();
        assert!(s.plausible());
    }

    #[test]
    fn requests_name_the_tracker_only_with_a_generation() {
        assert_eq!(request(None, None), json!({"op":"armies"}));
        assert_eq!(
            request(Some("abc"), Some(4)),
            json!({"op":"armies","epoch":"abc","since":4})
        );
        assert!(valid_id("00000020:00000065"));
        assert!(!valid_id("00000020-00000065") && !valid_id("0x20:65"));
    }

    /// Offline measurement (bridge-1209/measure_armies_1209.py writes the bodies): parse + fold time of each recorded
    /// answer, 20 passes. `HOI4_ARMIES_BODIES=<bodies.jsonl> cargo test --lib -- --ignored decode_time_of_recorded`
    #[test]
    #[ignore]
    fn decode_time_of_recorded_bodies() {
        let path = std::env::var("HOI4_ARMIES_BODIES").expect("HOI4_ARMIES_BODIES");
        let text = std::fs::read_to_string(path).unwrap();
        let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
        let (mut full, mut delta) = (Vec::new(), Vec::new());
        for _ in 0..20 {
            let mut s = Snapshot::default();
            for l in &lines {
                let t = std::time::Instant::now();
                let v: Value = serde_json::from_str(l).unwrap();
                let is_full = v["full"] == true;
                s.apply(&v).unwrap();
                let us = t.elapsed().as_secs_f64() * 1e6;
                if is_full {
                    full.push(us)
                } else {
                    delta.push(us)
                }
            }
        }
        let q = |v: &mut Vec<f64>, p: f64| {
            v.sort_by(f64::total_cmp);
            v[((v.len() - 1) as f64 * p) as usize]
        };
        eprintln!(
            "decode+apply us: full n={} p50={:.0} p95={:.0}; delta n={} p50={:.0} p95={:.0}",
            full.len(),
            q(&mut full, 0.5),
            q(&mut full, 0.95),
            delta.len(),
            q(&mut delta, 0.5),
            q(&mut delta, 0.95)
        );
    }

    #[test]
    fn an_armies_read_is_reused_only_in_its_hour_without_writes_and_while_young() {
        use std::time::Duration;
        let young = Duration::from_millis(100);
        assert!(reusable(10, 3, young, 10, 3));
        assert!(
            !reusable(10, 3, young, 11, 3),
            "another game hour reads again"
        );
        assert!(
            !reusable(10, 3, young, 10, 4),
            "a module write since reads again"
        );
        assert!(
            !reusable(10, 3, Duration::from_millis(900), 10, 3),
            "a paused hour reads again after the wall limit"
        );
    }
}
