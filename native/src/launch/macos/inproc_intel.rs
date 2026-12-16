//! bridge c9 F73 (10 Dec): the intelligence ledger's own view of an enemy for the player, through the in-process
//! module's read op `intel` (no family, nothing posted, nothing written). The module calls the game's own functions on
//! the main thread, as the ledger does every frame: the army line's getter (1.20.1 0x10023a400: the ledger's "Total
//! Number of Divisions: lo - hi", or NO_INTEL below the intel needed) and the intel level it rests on (0x100238820,
//! kinds civilian, army, navy, air; 100000 = full). The noise of the estimate is the game's own (a hash of the date and
//! the value), so this is exactly what the player's ledger shows, never the true count. The observer is always the
//! player (the module reads the player's tag itself).
use super::inproc::{self, Channel, Mode};
use crate::error::{Error, Result};
use serde_json::{json, Value};

pub(super) const SOURCE: &str =
    "the intelligence ledger's own estimate (the game's function, in-process module, nothing posted)";

/// The module's answer for one target tag id.
pub(super) fn read(ch: &mut Channel, target: i32) -> Result<Value> {
    let reply = ch.call_raw(json!({"op":"intel","target":target}))?;
    if reply["ok"] != json!(true) {
        return Err(Error::new(
            "inproc_refused",
            format!(
                "the module did not read the ledger: {}",
                reply["reason"].as_str().unwrap_or("no reason given")
            ),
        ));
    }
    Ok(reply)
}

/// One kept intel row: the game hour it was read, the module write count then, the front fingerprint then (None:
/// not a front), and the row.
#[derive(Clone)]
struct KeptRow {
    hour: i32,
    writes: u64,
    front: Option<u64>,
    row: Value,
}
static KEPT: std::sync::Mutex<Option<std::collections::HashMap<i32, KeptRow>>> =
    std::sync::Mutex::new(None);

/// The front fingerprint of each target the player is at war with or whose border the player's divisions hold
/// (`attach_borders` sets it; target -> fingerprint of the border's states and the divisions in them).
static FRONTS: std::sync::Mutex<Option<std::collections::HashMap<i32, u64>>> =
    std::sync::Mutex::new(None);

/// The game day of a raw game hour (24-hour windows; the reuse key only).
pub(super) fn day_of(hour: i32) -> i32 {
    hour.div_euclid(24)
}

/// The longest a front row is kept, in game hours, when its front did not change.
pub(super) const FRONT_MAX_HOURS: i32 = 6;

/// Pure: whether a kept row may answer now. Any module request since that may change the game reads again. A front
/// row (a country at war with the player, or one whose border the player's divisions hold) is read again in every
/// game hour in which its front changed (a province changed hands, divisions came or went on either side of it:
/// battles start and end there) and at least every `FRONT_MAX_HOURS`; any other row once a game day.
pub(super) fn row_reusable(
    kept: (i32, u64, Option<u64>),
    hour: i32,
    writes: u64,
    front: Option<u64>,
) -> bool {
    let (kept_hour, kept_writes, kept_front) = kept;
    if kept_writes != writes || hour < kept_hour {
        return false;
    }
    match front {
        Some(fp) => kept_front == Some(fp) && hour - kept_hour < FRONT_MAX_HOURS,
        None => day_of(kept_hour) == day_of(hour),
    }
}

/// The front fingerprint of a border row (pure): its own and the neighbour's border states, whether it is hostile,
/// and the divisions on both sides.
pub(super) fn border_front(row: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for k in [
        "own_border_states",
        "neighbour_states",
        "hostile",
        "hostile_divisions_in_border_states",
        "neighbour_divisions_in_border_states",
        "own_divisions_in_border_states",
        "uncovered_own_border_states",
    ] {
        row[k].to_string().hash(&mut h);
    }
    h.finish()
}

/// Whether a border row is a front: the neighbour is hostile, or the player's divisions hold that border.
pub(super) fn is_front(row: &Value) -> bool {
    row["hostile"] == json!(true) || row["covered"] == json!(true)
}

/// `read_many` for the hourly war and border rows, by the reuse rule of `row_reusable`: only the rows that must be
/// read again are asked, in one main-thread job (live, the read of every row cost a frame every picture: 16.5 ms
/// median, 611 ms max). `at_war` names targets that are fronts by the war itself (their fingerprint is the one the
/// last border read set, or none: then every `FRONT_MAX_HOURS`). Each row carries `read_hour`, the game hour of the
/// read it is from, so a consumer can refuse a row too old for its use. A direct ledger call (`ledger`) always reads.
pub(super) fn read_many_kept(
    ch: &mut Channel,
    targets: &[i32],
    at_war: &[i32],
) -> std::collections::HashMap<i32, Result<Value>> {
    let mut want: Vec<i32> = targets.iter().copied().filter(|t| *t > 0).collect();
    want.sort_unstable();
    want.dedup();
    let Some(hour) = crate::image::store().hour() else {
        return read_many(ch, &want);
    };
    let writes = inproc::writes();
    let fronts = FRONTS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .unwrap_or_default();
    // a war target with no border fingerprint is a front all the same: a fixed fingerprint keeps it to the hour limit
    let front_of = |t: i32| {
        fronts
            .get(&t)
            .copied()
            .or_else(|| at_war.contains(&t).then_some(0))
    };
    let mut out = std::collections::HashMap::new();
    let mut stale: Vec<i32> = Vec::new();
    {
        let kept = KEPT.lock().unwrap_or_else(|p| p.into_inner());
        for &t in &want {
            match kept.as_ref().and_then(|k| k.get(&t)) {
                Some(k) if row_reusable((k.hour, k.writes, k.front), hour, writes, front_of(t)) => {
                    out.insert(t, Ok(k.row.clone()));
                }
                _ => stale.push(t),
            }
        }
    }
    if stale.is_empty() {
        return out;
    }
    let got = read_many(ch, &stale);
    let mut kept = KEPT.lock().unwrap_or_else(|p| p.into_inner());
    let kept = kept.get_or_insert_with(Default::default);
    for (t, mut r) in got {
        if let Ok(v) = r.as_mut() {
            v["read_hour"] = json!(hour);
            kept.insert(
                t,
                KeptRow {
                    hour,
                    writes,
                    front: front_of(t),
                    row: v.clone(),
                },
            );
        }
        out.insert(t, r);
    }
    out
}

/// The module's answers for many target tag ids in one main-thread job (`intel` with `targets`); a module without it
/// is asked one target at a time. Every target gets its answer or its error.
pub(super) fn read_many(
    ch: &mut Channel,
    targets: &[i32],
) -> std::collections::HashMap<i32, Result<Value>> {
    let mut out = std::collections::HashMap::new();
    let mut want: Vec<i32> = targets.iter().copied().filter(|t| *t > 0).collect();
    want.sort_unstable();
    want.dedup();
    for part in want.chunks(64) {
        let list = part
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        match ch.call_raw(json!({"op":"intel","targets":list})) {
            Ok(reply) if reply["ok"] == json!(true) => {
                for row in reply["rows"].as_array().into_iter().flatten() {
                    if let Some(t) = row["target"].as_i64() {
                        out.insert(t as i32, Ok(row.clone()));
                    }
                }
                for t in part {
                    out.entry(*t).or_insert_with(|| {
                        Err(Error::new(
                            "torn_read",
                            "the module's answer has no row for this target",
                        ))
                    });
                }
            }
            Ok(reply)
                if reply["error"]
                    .as_str()
                    .or(reply["reason"].as_str())
                    .is_some_and(|e| e.contains("targets")) =>
            {
                for t in part {
                    out.insert(*t, read(ch, *t));
                }
            }
            Ok(reply) => {
                let why = reply["reason"]
                    .as_str()
                    .or(reply["error"].as_str())
                    .unwrap_or("no reason given")
                    .to_string();
                for t in part {
                    out.insert(
                        *t,
                        Err(Error::new(
                            "inproc_refused",
                            format!("the module did not read the ledger: {why}"),
                        )),
                    );
                }
            }
            Err(e) => {
                for t in part {
                    out.insert(*t, Err(Error::new(e.code, e.message.clone())));
                }
            }
        }
    }
    out
}

/// A level of the reply (0..100000) as a fraction; None where the game has none (-1, or out of range).
pub(super) fn fraction(v: &Value) -> Option<f64> {
    let n = v.as_i64()?;
    (0..=100_000).contains(&n).then(|| n as f64 / 100_000.0)
}

/// The fields one war row gains from a reply (pure): own_intel {civilian, army, navy, air} as fractions,
/// own_naval_intel (the navy one), enemy_army_estimate {has_intel, divisions_low, divisions_high, source}.
pub(super) fn row_fields(reply: &Value) -> Value {
    let l = &reply["intel_level"];
    let e = &reply["army_estimate"];
    let has = e["has_intel"] == json!(true);
    json!({
        "own_intel": {"civilian": fraction(&l[0]), "army": fraction(&l[1]), "navy": fraction(&l[2]),
                      "air": fraction(&l[3]), "source": SOURCE},
        "own_naval_intel": fraction(&l[2]),
        "enemy_army_estimate": {"has_intel": has,
            "divisions_low": if has { e["lo"].clone() } else { Value::Null },
            "divisions_high": if has { e["hi"].clone() } else { Value::Null },
            "ledger_text": if has { json!(format!("{} - {}", e["lo"], e["hi"])) } else { json!("NO_INTEL") },
            "source": SOURCE, "read_hour": reply.get("read_hour").cloned().unwrap_or(Value::Null)},
    })
}

pub(super) const SURRENDER_SOURCE: &str =
    "the war view's own surrender functions (progress of the limit and the limit, in-process module, nothing posted)";

/// The game's surrender progress (0..1 of the limit) and limit for `key` from one module entry (pure); the formula's
/// earlier values stay under `<key>_formula` / `<key>_limit_formula` for comparison.
pub(super) fn surrender_fields(into: &mut Value, key: &str, entry: &Value) {
    let (Some(p), Some(l)) = (entry["progress"].as_i64(), entry["limit"].as_i64()) else {
        return;
    };
    let Some(o) = into.as_object_mut() else {
        return;
    };
    let r4 = |v: i64| (v.clamp(0, 100_000) as f64 / 100_000.0 * 10_000.0).round() / 10_000.0;
    if let Some(old) = o.remove(key) {
        o.insert(format!("{key}_formula"), old);
    }
    if let Some(old) = o.remove(&format!("{key}_limit")) {
        o.insert(format!("{key}_limit_formula"), old);
    }
    o.remove(&format!("{key}_reason"));
    o.insert(key.to_string(), json!(r4(p)));
    o.insert(format!("{key}_limit"), json!(r4(l)));
    o.insert(format!("{key}_basis"), json!(SURRENDER_SOURCE));
}

/// The module's surrender answer for the tag ids (at most 64).
fn read_surrender(ch: &mut Channel, tags: &[i64]) -> Result<Value> {
    let list = tags
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let reply = ch.call_raw(json!({"op":"surrender","tags":list}))?;
    if reply["ok"] != json!(true) {
        return Err(Error::new(
            "inproc_refused",
            format!(
                "the module did not read surrender progress: {}",
                reply["reason"].as_str().unwrap_or("no reason given")
            ),
        ));
    }
    Ok(reply)
}

/// The surrender answer applied to a wars answer (pure): each row by its enemy_tag_id, the player at the top level.
pub(super) fn apply_surrender(wars: &mut Value, reply: &Value) {
    surrender_fields(wars, "own_surrender_progress", &reply["player"]);
    let by_id: std::collections::HashMap<i64, &Value> = reply["countries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["live"] == json!(true))
        .filter_map(|c| Some((c["tag_id"].as_i64()?, c)))
        .collect();
    for row in wars["wars"].as_array_mut().into_iter().flatten() {
        if let Some(e) = row["enemy_tag_id"].as_i64().and_then(|id| by_id.get(&id)) {
            surrender_fields(row, "enemy_surrender_progress", e);
        }
    }
}

/// Every war row of a wars answer (rows with `enemy_tag_id`) gains the ledger fields; without a module (or in gui
/// mode) the rows keep their nulls and say why.
pub(super) fn attach_wars(wars: &mut Value) {
    let Some(rows) = wars["wars"].as_array_mut() else {
        return;
    };
    if rows.is_empty() {
        return;
    }
    let mut ch = (inproc::mode() != Mode::Gui)
        .then(Channel::connect)
        .flatten();
    let ids: Vec<i64> = rows
        .iter()
        .filter_map(|r| r["enemy_tag_id"].as_i64())
        .take(64)
        .collect();
    let surrender = match ch.as_mut() {
        Some(c) if !ids.is_empty() => read_surrender(c, &ids).ok(),
        _ => None,
    };
    let mut many = match ch.as_mut() {
        Some(c) => {
            let war: Vec<i32> = ids.iter().map(|t| *t as i32).collect();
            read_many_kept(c, &war, &war)
        }
        None => Default::default(),
    };
    for row in rows.iter_mut() {
        let Some(target) = row["enemy_tag_id"].as_i64() else {
            continue;
        };
        let got = match many.remove(&(target as i32)) {
            Some(got) => got,
            None if ch.is_some() => {
                Err(Error::new("torn_read", "no ledger answer for this target"))
            }
            None => Err(Error::new(
                "inproc_unavailable",
                "the in-process module is not connected (the ledger estimate needs it)",
            )),
        };
        match got {
            Ok(reply) => {
                if let (Some(o), Value::Object(add)) = (row.as_object_mut(), row_fields(&reply)) {
                    o.remove("own_naval_intel_reason");
                    o.extend(add);
                }
            }
            Err(e) => {
                row["enemy_army_estimate"] = Value::Null;
                row["enemy_army_estimate_reason"] = json!(format!("{}: {}", e.code, e.message));
            }
        }
    }
    if let Some(reply) = surrender {
        apply_surrender(wars, &reply);
    }
}

/// c10 (seat E's H1): the intelligence ledger as the player's ledger window shows it, for the countries asked:
/// per tag the army estimate (divisions low - high, or NO_INTEL) and the player's intel levels on it. The game's
/// own functions, the player as observer; never the true count.
pub(super) fn ledger(process: &dyn crate::platform::Process, tags: &[String]) -> Result<Value> {
    let ids: Vec<(String, Option<i32>)> = super::ui::read(process, |r, image| {
        Ok(tags
            .iter()
            .map(|t| {
                (
                    t.clone(),
                    super::diplomacy_state::tag_index_of(r, image, t).ok(),
                )
            })
            .collect())
    })?;
    let mut ch = if inproc::mode() == Mode::Gui {
        None
    } else {
        Channel::connect()
    }
    .ok_or_else(|| {
        Error::new(
            "inproc_unavailable",
            "the in-process module is not connected (the ledger needs it)",
        )
    })?;
    let mut rows = Vec::new();
    let mut many = read_many(
        &mut ch,
        &ids.iter().filter_map(|(_, id)| *id).collect::<Vec<_>>(),
    );
    for (tag, id) in ids {
        let Some(id) = id else {
            rows.push(json!({"tag": tag, "error": "unknown_tag"}));
            continue;
        };
        match many
            .remove(&id)
            .unwrap_or_else(|| Err(Error::new("torn_read", "no ledger answer for this target")))
        {
            Ok(reply) => {
                let f = row_fields(&reply);
                rows.push(json!({"tag": tag, "army_estimate": f["enemy_army_estimate"], "intel": f["own_intel"]}));
            }
            Err(e) => rows.push(json!({"tag": tag, "error": format!("{}: {}", e.code, e.message)})),
        }
    }
    Ok(json!({"countries": rows, "source": SOURCE}))
}

/// c10 (seat C's border check): each border row gains `neighbour_army_estimate`, the intelligence ledger's own
/// estimate of that neighbour's whole army (what the player's ledger shows; NO_INTEL as has_intel false), so the
/// divisions the map does not show can be bounded. `ids` maps a tag to its tag id; a row whose estimate cannot be
/// read says null with the reason.
pub(super) fn attach_borders(wars: &mut Value, ids: &std::collections::HashMap<String, i32>) {
    let Some(rows) = wars["borders"].as_array_mut() else {
        return;
    };
    if rows.is_empty() {
        return;
    }
    let mut ch = (inproc::mode() != Mode::Gui)
        .then(Channel::connect)
        .flatten();
    let wanted: Vec<i32> = rows
        .iter()
        .take(64)
        .filter_map(|row| {
            row["neighbour_tag"]
                .as_str()
                .and_then(|t| ids.get(t))
                .copied()
        })
        .collect();
    // the fronts first: a front whose border changed is read again this hour
    let fronts: std::collections::HashMap<i32, u64> = rows
        .iter()
        .take(64)
        .filter(|row| is_front(row))
        .filter_map(|row| {
            Some((
                *row["neighbour_tag"].as_str().and_then(|t| ids.get(t))?,
                border_front(row),
            ))
        })
        .collect();
    *FRONTS.lock().unwrap_or_else(|p| p.into_inner()) = Some(fronts);
    let many = match ch.as_mut() {
        Some(c) => read_many_kept(c, &wanted, &[]),
        None => Default::default(),
    };
    for row in rows.iter_mut().take(64) {
        let Some(id) = row["neighbour_tag"]
            .as_str()
            .and_then(|t| ids.get(t))
            .copied()
        else {
            row["neighbour_army_estimate"] = Value::Null;
            row["neighbour_army_estimate_reason"] = json!("the neighbour's tag id was not read");
            continue;
        };
        let got = match many.get(&id) {
            Some(Ok(v)) => Ok(v.clone()),
            Some(Err(e)) => Err(Error::new(e.code, e.message.clone())),
            None => Err(Error::new(
                "inproc_unavailable",
                "the in-process module is not connected (the ledger estimate needs it)",
            )),
        };
        match got {
            Ok(reply) => {
                row["neighbour_army_estimate"] = row_fields(&reply)["enemy_army_estimate"].clone();
                row["neighbour_intel_army"] = row_fields(&reply)["own_intel"]["army"].clone();
            }
            Err(e) => {
                row["neighbour_army_estimate"] = Value::Null;
                row["neighbour_army_estimate_reason"] = json!(format!("{}: {}", e.code, e.message));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_becomes_the_ledger_fields() {
        let reply = json!({"ok":true,"player_tag_id":3,"target":7,
            "army_estimate":{"has_intel":true,"lo":38,"hi":52},"intel_level":[25000, 41000, 12500, -1]});
        let f = row_fields(&reply);
        assert_eq!(f["own_naval_intel"], json!(0.125));
        assert_eq!(f["own_intel"]["army"], json!(0.41));
        assert_eq!(f["own_intel"]["air"], Value::Null);
        assert_eq!(f["enemy_army_estimate"]["divisions_low"], 38);
        assert_eq!(f["enemy_army_estimate"]["ledger_text"], "38 - 52");
        let none = json!({"ok":true,"army_estimate":{"has_intel":false,"lo":0,"hi":0},"intel_level":[0,0,0,0]});
        let f = row_fields(&none);
        assert_eq!(f["enemy_army_estimate"]["divisions_low"], Value::Null);
        assert_eq!(f["enemy_army_estimate"]["ledger_text"], "NO_INTEL");
        assert_eq!(f["own_naval_intel"], json!(0.0));
    }

    #[test]
    fn the_games_surrender_progress_replaces_the_formula_and_keeps_it_beside() {
        let mut wars = json!({"own_surrender_progress":0.1,"own_surrender_progress_limit":0.8,
            "wars":[{"enemy_tag_id":7,"enemy_surrender_progress":0.0,"enemy_surrender_progress_limit":0.8},
                    {"enemy_tag_id":9,"enemy_surrender_progress":null,"enemy_surrender_progress_reason":"not_read"}]});
        let reply = json!({"ok":true,"player":{"progress":12000,"limit":80000},
            "countries":[{"tag_id":7,"live":true,"progress":25000,"limit":30000},{"tag_id":9,"live":false,"progress":0,"limit":0}]});
        apply_surrender(&mut wars, &reply);
        assert_eq!(wars["own_surrender_progress"], json!(0.12));
        let fra = &wars["wars"][0];
        assert_eq!(fra["enemy_surrender_progress"], json!(0.25));
        assert_eq!(fra["enemy_surrender_progress_limit"], json!(0.3));
        assert_eq!(fra["enemy_surrender_progress_limit_formula"], json!(0.8));
        assert_eq!(
            fra["enemy_surrender_progress_basis"],
            json!(SURRENDER_SOURCE)
        );
        // a country the module did not find keeps the formula's answer
        assert_eq!(
            wars["wars"][1]["enemy_surrender_progress_reason"],
            json!("not_read")
        );
    }

    #[test]
    fn rows_without_a_module_keep_their_nulls_and_say_why() {
        let mut wars =
            json!({"wars":[{"enemy":{"tag":"POL"},"enemy_tag_id":7,"own_naval_intel":null}]});
        // no module socket in the test environment
        attach_wars(&mut wars);
        let row = &wars["wars"][0];
        assert_eq!(row["own_naval_intel"], Value::Null);
        assert!(row["enemy_army_estimate_reason"].is_string());
    }

    #[test]
    fn intel_rows_are_kept_by_game_day_and_reads_do_not_count_as_writes() {
        assert_eq!(day_of(0), 0);
        assert_eq!(day_of(23), 0);
        assert_eq!(day_of(24), 1);
        assert_eq!(day_of(-1), -1);
        assert!(super::inproc::is_read_op("intel"));
        assert!(super::inproc::is_read_op("armies"));
        assert!(!super::inproc::is_read_op("post"));
        assert!(!super::inproc::is_read_op("post_many"));
        assert!(!super::inproc::is_read_op("load_save"));
        assert!(!super::inproc::is_read_op("click"));
    }

    #[test]
    fn a_ledger_row_says_the_game_hour_it_was_read() {
        let r = row_fields(
            &json!({"intel_level": [1, 2, 3, 4], "army_estimate": {"has_intel": false}, "read_hour": 60791051}),
        );
        assert_eq!(r["enemy_army_estimate"]["read_hour"], json!(60791051));
    }

    #[test]
    fn intel_rows_refresh_by_the_war_rule() {
        let (h, w) = (240, 5);
        // peace, no front: once a game day
        assert!(row_reusable((h, w, None), h + 23, w, None));
        assert!(!row_reusable((h, w, None), h + 24, w, None));
        // a front: kept while unchanged, under 6 game hours
        assert!(row_reusable((h, w, Some(7)), h + 5, w, Some(7)));
        assert!(
            !row_reusable((h, w, Some(7)), h + 6, w, Some(7)),
            "at least every 6 game hours"
        );
        assert!(
            !row_reusable((h, w, Some(7)), h + 1, w, Some(8)),
            "its front changed: read in this hour"
        );
        assert!(
            !row_reusable((h, w, None), h + 1, w, Some(7)),
            "it became a front"
        );
        // any module write, or an hour before the read (a load): read again
        assert!(!row_reusable((h, w, None), h + 1, w + 1, None));
        assert!(!row_reusable((h, w, None), h - 1, w, None));
    }

    #[test]
    fn a_border_front_changes_when_a_state_or_the_divisions_at_it_change() {
        let row = json!({"own_border_states": [42, 51], "neighbour_states": [980], "hostile": true, "covered": true,
            "hostile_divisions_in_border_states": 6, "own_divisions_in_border_states": 43,
            "neighbour_army_estimate": {"divisions_low": 15}});
        let fp = border_front(&row);
        let mut est = row.clone();
        est["neighbour_army_estimate"] = json!({"divisions_low": 99});
        assert_eq!(
            border_front(&est),
            fp,
            "the estimate itself is not the front"
        );
        let mut moved = row.clone();
        moved["neighbour_states"] = json!([980, 981]);
        assert_ne!(border_front(&moved), fp);
        let mut fought = row.clone();
        fought["hostile_divisions_in_border_states"] = json!(4);
        assert_ne!(border_front(&fought), fp);
        assert!(is_front(&row));
        assert!(!is_front(&json!({"hostile": false, "covered": false})));
    }
}
