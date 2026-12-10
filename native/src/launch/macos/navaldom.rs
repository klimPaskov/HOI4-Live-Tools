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
    let mut out = Vec::new();
    for part in regions.chunks(CHUNK) {
        let objs: Vec<u64> = part.iter().map(|r| r.0).collect();
        let answers = read_chunk(&mut ch, &objs)?;
        for ((_, id, name), m) in part.iter().zip(&answers) {
            if let Some(v) = row(*id, name.as_deref(), m, threshold) {
                out.push(v);
            }
        }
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

    #[test]
    fn the_controlled_threshold_comes_from_the_defines() {
        let d = "\tAIR_BASE_DOMINANCE_FACTOR = 0.02,\n\tDOMINANCE_CONTROLLED_THRESHOLD_RATIO = 0.60, -- Percentage\n";
        assert_eq!(controlled_threshold(d), Some(0.6));
        assert_eq!(controlled_threshold("X = 1"), None);
    }
}
