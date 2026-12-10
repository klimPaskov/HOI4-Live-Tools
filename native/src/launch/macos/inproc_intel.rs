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
            "source": SOURCE},
    })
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
    for row in rows {
        let Some(target) = row["enemy_tag_id"].as_i64() else {
            continue;
        };
        let got = match ch.as_mut() {
            Some(c) => read(c, target as i32),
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
    fn rows_without_a_module_keep_their_nulls_and_say_why() {
        let mut wars =
            json!({"wars":[{"enemy":{"tag":"POL"},"enemy_tag_id":7,"own_naval_intel":null}]});
        // no module socket in the test environment
        attach_wars(&mut wars);
        let row = &wars["wars"][0];
        assert_eq!(row["own_naval_intel"], Value::Null);
        assert!(row["enemy_army_estimate_reason"].is_string());
    }
}
