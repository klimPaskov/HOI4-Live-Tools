//! bridge c9 (coordinator 12:36, Sealion's launch gate): naval dominance per strategic sea region, the player's own
//! view, through the in-process module's read op `dominance` (nothing posted, nothing written). The module calls the
//! region dominance tooltip's own functions on the main thread (1.20.1: the tooltip 0x1025f14c0 calls the player side's
//! dominance 0x1025f1ac0, the enemy side's 0x1025f1bd0 and the player's record 0x1025f1380 before formatting
//! NAVAL_DOMINANCE_CURRENT_VALUE "Control ratio ... Current dominance"). The control ratio is the player side's share,
//! own / (own + enemy), exactly as the tooltip divides; a region is controlled at
//! NDefines DOMINANCE_CONTROLLED_THRESHOLD_RATIO (0.60 in 1.20.1).
use super::inproc::{self, Channel, Mode};
use crate::error::{Error, Result};
use serde_json::{json, Value};

pub(super) const SOURCE: &str =
    "the region dominance tooltip's own functions (in-process module, nothing posted)";
const FP: f64 = 100_000.0;
const CHUNK: usize = 64;

/// One region row from the module's answer (pure). None for a land region (no dominance object).
pub(super) fn row(id: i32, name: Option<&str>, m: &Value, threshold: Option<f64>) -> Option<Value> {
    if m["naval"] != json!(true) {
        return None;
    }
    let own = m["own"].as_i64().unwrap_or(0);
    let enemy = m["enemy"].as_i64().unwrap_or(0);
    let sum = own.saturating_add(enemy);
    let share = (sum > 0).then(|| ((own.max(0) as f64 / sum as f64) * 1000.0).round() / 1000.0);
    let rec = m["record"] == json!(true);
    Some(json!({
        "region_id": id, "name": name,
        "own_dominance": share,
        "own_side_dominance": (own as f64 / FP * 10.0).round() / 10.0,
        "enemy_side_dominance": (enemy as f64 / FP * 10.0).round() / 10.0,
        "controlled": match (share, threshold) { (Some(s), Some(t)) => json!(s >= t), _ => Value::Null },
        "contested_by_enemy": enemy > 0,
        "own_current": rec.then(|| (m["current"].as_i64().unwrap_or(0) as f64 / FP * 10.0).round() / 10.0),
        "own_target": rec.then(|| (m["target"].as_i64().unwrap_or(0) as f64 / FP * 10.0).round() / 10.0),
    }))
}

/// The module's answer for a list of region objects (at most 64).
fn read_chunk(ch: &mut Channel, objs: &[u64]) -> Result<Vec<Value>> {
    let list = objs
        .iter()
        .map(|a| format!("{a:x}"))
        .collect::<Vec<_>>()
        .join(",");
    let reply = ch.call_raw(json!({"op":"dominance","objs":list}))?;
    if reply["ok"] != json!(true) {
        return Err(Error::new(
            "inproc_refused",
            format!(
                "the module did not read naval dominance: {}",
                reply["reason"].as_str().unwrap_or("no reason given")
            ),
        ));
    }
    let rows = reply["regions"].as_array().cloned().unwrap_or_default();
    if rows.len() != objs.len() {
        return Err(Error::new(
            "torn_read",
            format!("{} regions asked, {} answered", objs.len(), rows.len()),
        ));
    }
    Ok(rows)
}

/// Every sea region's dominance row, or the reason it is not read.
pub(super) fn sea_regions(
    regions: &[(u64, i32, Option<String>)],
    threshold: Option<f64>,
) -> Result<Vec<Value>> {
    if inproc::mode() == Mode::Gui {
        return Err(Error::new(
            "inproc_unavailable",
            "gui mode: naval dominance needs the in-process module",
        ));
    }
    let mut ch = Channel::connect().ok_or_else(|| {
        Error::new(
            "inproc_unavailable",
            "the in-process module is not connected (naval dominance needs it)",
        )
    })?;
    let parts: Vec<Vec<u64>> = regions
        .chunks(CHUNK)
        .map(|p| p.iter().map(|r| r.0).collect())
        .collect();
    // in a picture every chunk after the first is asked at once on its own one-off connection: the module runs each
    // on the game's main thread, so asked one after another a picture waited for the main thread once per chunk
    // (five times for the 304 regions of 1.20: 46-52 ms of the fleets section's 76-85 ms, the picture's critical path)
    let on_image = crate::image::on_image();
    let extra = |objs: &[u64]| -> Result<Option<Vec<Value>>> {
        crate::image::with_image_mark(|| match Channel::connect() {
            Some(mut c) => read_chunk(&mut c, objs).map(Some),
            None => Ok(None),
        })
    };
    let answers = gather(&parts, on_image, &extra, &mut |objs| {
        read_chunk(&mut ch, objs)
    })?;
    let mut out = Vec::new();
    for ((_, id, name), m) in regions.iter().zip(&answers) {
        if let Some(v) = row(*id, name.as_deref(), m, threshold) {
            out.push(v);
        }
    }
    Ok(out)
}

/// One answer per object of `parts`, in their order. `concurrent` (a picture's read): the first part on the caller's
/// channel while every later part is asked at once through `extra` on its own connection; a part `extra` could not
/// connect for (the module's client cap, no socket) is asked afterwards on the caller's channel, so the answers are
/// the sequential read's. Outside a picture every part goes over the caller's channel in turn (a held session lease
/// would make a second connection wait for it). Any refused or torn part fails the whole read, as one by one.
fn gather(
    parts: &[Vec<u64>],
    concurrent: bool,
    extra: &(dyn Fn(&[u64]) -> Result<Option<Vec<Value>>> + Sync),
    own: &mut dyn FnMut(&[u64]) -> Result<Vec<Value>>,
) -> Result<Vec<Value>> {
    let mut done: Vec<Option<Vec<Value>>> = vec![None; parts.len()];
    if concurrent && parts.len() > 1 {
        let later = std::thread::scope(|s| {
            let handles: Vec<_> = parts[1..]
                .iter()
                .map(|p| s.spawn(move || extra(p)))
                .collect();
            let first = own(&parts[0]);
            let later: Vec<Result<Option<Vec<Value>>>> = handles
                .into_iter()
                .map(|h| {
                    h.join().unwrap_or_else(|_| {
                        Err(Error::new(
                            "internal_error",
                            "a dominance chunk's thread panicked",
                        ))
                    })
                })
                .collect();
            first.map(|f| (f, later))
        })?;
        done[0] = Some(later.0);
        for (slot, r) in done[1..].iter_mut().zip(later.1) {
            *slot = r?;
        }
    }
    let mut out = Vec::new();
    for (p, d) in parts.iter().zip(done) {
        out.extend(match d {
            Some(a) => a,
            None => own(p)?,
        });
    }
    Ok(out)
}

/// NDefines DOMINANCE_CONTROLLED_THRESHOLD_RATIO from the install's defines text.
pub(super) fn controlled_threshold(defines: &str) -> Option<f64> {
    defines.lines().find_map(|l| {
        let l = l.split("--").next()?.trim();
        let (k, v) = l.split_once('=')?;
        (k.trim() == "DOMINANCE_CONTROLLED_THRESHOLD_RATIO")
            .then(|| v.trim().trim_end_matches(',').trim().parse().ok())
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sea_region_row_is_the_tooltips_control_ratio() {
        let m = json!({"obj":"0x1","naval":true,"own":300_000_000i64,"enemy":100_000_000i64,"record":true,
                       "current":250_000_000i64,"target":300_000_000i64});
        let r = row(7, Some("North Sea"), &m, Some(0.6)).unwrap();
        assert_eq!(r["own_dominance"], json!(0.75));
        assert_eq!(r["controlled"], json!(true));
        assert_eq!(r["own_side_dominance"], json!(3000.0));
        assert_eq!(r["own_target"], json!(3000.0));
        let none = json!({"naval":true,"own":0,"enemy":0,"record":false});
        let r = row(8, None, &none, Some(0.6)).unwrap();
        assert_eq!(r["own_dominance"], Value::Null);
        assert_eq!(r["controlled"], Value::Null);
        assert!(row(9, None, &json!({"naval":false}), Some(0.6)).is_none());
    }

    /// A fake module: one answer per object (its address as `own`); every call waits until `want` calls are in
    /// flight at once (or a bound), the way the game's main thread serves the requests queued before its next drain.
    struct FakeModule {
        in_flight: std::sync::Mutex<usize>,
        cv: std::sync::Condvar,
        peak: std::sync::atomic::AtomicUsize,
        want: usize,
    }
    impl FakeModule {
        fn new(want: usize) -> Self {
            FakeModule {
                in_flight: Default::default(),
                cv: Default::default(),
                peak: Default::default(),
                want,
            }
        }
        fn answer(&self, objs: &[u64]) -> Vec<Value> {
            let mut n = self.in_flight.lock().unwrap();
            *n += 1;
            self.peak.fetch_max(*n, std::sync::atomic::Ordering::SeqCst);
            self.cv.notify_all();
            let bound = std::time::Duration::from_millis(500);
            let (mut n, _) = self
                .cv
                .wait_timeout_while(n, bound, |n| *n < self.want)
                .unwrap();
            *n -= 1;
            objs.iter().map(|o| json!({"obj": format!("0x{o:x}"), "naval": true, "own": *o as i64, "enemy": 0})).collect()
        }
    }

    fn parts(regions: u64) -> Vec<Vec<u64>> {
        (1..=regions)
            .collect::<Vec<_>>()
            .chunks(CHUNK)
            .map(<[u64]>::to_vec)
            .collect()
    }

    #[test]
    fn a_pictures_dominance_chunks_are_in_flight_at_once_and_answer_as_one_by_one() {
        // 1.20's 304 strategic regions: five chunks of the module's 64
        let p = parts(304);
        let seq = {
            let m = FakeModule::new(1);
            gather(
                &p,
                false,
                &|_| panic!("no second connection outside a picture"),
                &mut |o| Ok(m.answer(o)),
            )
            .unwrap()
        };
        let m = FakeModule::new(p.len());
        let got = gather(&p, true, &|o| Ok(Some(m.answer(o))), &mut |o| {
            Ok(m.answer(o))
        })
        .unwrap();
        assert_eq!(
            got, seq,
            "the concurrent read answers exactly as the sequential one, in region order"
        );
        assert_eq!(got.len(), 304);
        assert_eq!(
            m.peak.load(std::sync::atomic::Ordering::SeqCst),
            p.len(),
            "every chunk waited for one drain"
        );
    }

    #[test]
    fn a_refused_extra_connection_is_asked_on_the_own_channel_and_an_error_fails_the_read() {
        let p = parts(304);
        let m = FakeModule::new(1);
        let seq = gather(&p, false, &|_| Ok(None), &mut |o| Ok(m.answer(o))).unwrap();
        // the module's client cap refuses the third and fifth chunk's connection
        let refused = |o: &[u64]| Ok((o[0] != 129 && o[0] != 257).then(|| m.answer(o)));
        let got = gather(&p, true, &refused, &mut |o| Ok(m.answer(o))).unwrap();
        assert_eq!(got, seq);
        // a torn chunk on a second connection fails the whole read (no partial sea picture)
        let torn = |o: &[u64]| {
            if o[0] == 193 {
                Err(Error::new("torn_read", "64 regions asked, 63 answered"))
            } else {
                Ok(Some(m.answer(o)))
            }
        };
        let e = gather(&p, true, &torn, &mut |o| Ok(m.answer(o))).unwrap_err();
        assert_eq!(e.code, "torn_read");
    }

    #[test]
    fn the_controlled_threshold_comes_from_the_defines() {
        let d = "\tAIR_BASE_DOMINANCE_FACTOR = 0.02,\n\tDOMINANCE_CONTROLLED_THRESHOLD_RATIO = 0.60, -- Percentage\n";
        assert_eq!(controlled_threshold(d), Some(0.6));
        assert_eq!(controlled_threshold("X = 1"), None);
    }
}
