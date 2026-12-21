//! The snapshot's `divisions` section: one row per own division with what unit control and the executor decide on
//! every game hour, composed from reads that already exist, so it costs no new memory layout:
//! - hoi4_supply (rows): army, province, state, strength (hp_percent), organisation and its ratio to the template's
//!   maximum, supply percent and band;
//! - hoi4_battles: the battle a division fights in (id, side, engaged or reserve, the battle's province);
//! - hoi4_province_controllers: the controllers of the province's land neighbours (foreign ones listed);
//! - the section's own memory of earlier hours: organisation and strength trend per game hour over the last hours
//!   (kept here, keyed by division id; a division seen for the first time has no trend yet).
//!
//! Everything is the player's own or what the map shows (controller colours), so the section is the same in both
//! views.
use crate::error::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Mutex;

/// Hours of history kept per division for the trends.
const KEEP_HOURS: i32 = 24;

/// One look at a division: (game hour, organisation ratio or organisation, strength 0..1).
type Look = (i32, Option<f64>, Option<f64>);

fn history() -> &'static Mutex<HashMap<String, VecDeque<Look>>> {
    static H: std::sync::OnceLock<Mutex<HashMap<String, VecDeque<Look>>>> =
        std::sync::OnceLock::new();
    H.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Forget every division's history (after a save load: the ids may name other divisions).
pub fn forget() {
    history().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// The section body at game hour `hour`. `call` runs a read tool on the current image.
pub fn body(hour: i32, call: &dyn Fn(&str, &Value) -> Result<Value>) -> Result<Value> {
    let supply = call("hoi4_supply", &json!({"summary": false}))?;
    let battles = call(BATTLES_TOOL, &battles_args()).ok();
    body_from(hour, supply, battles, call)
}

/// The battles read the section is composed with (tool and arguments): a caller may read it beside the supply read.
pub const BATTLES_TOOL: &str = "hoi4_battles";
pub fn battles_args() -> Value {
    json!({"limit": 200, "divisions": false})
}

/// The section body from its supply and battles reads (read by the caller); `call` reads the controllers.
pub fn body_from(
    hour: i32,
    supply: Value,
    battles: Option<Value>,
    call: &dyn Fn(&str, &Value) -> Result<Value>,
) -> Result<Value> {
    let rows = supply["divisions"].as_array().cloned().unwrap_or_default();
    let provinces: BTreeSet<i64> = rows
        .iter()
        .filter_map(|r| r["province_id"].as_i64())
        .collect();
    let controllers = if provinces.is_empty() {
        None
    } else {
        let list: Vec<i64> = provinces.iter().copied().take(2048).collect();
        call(
            "hoi4_province_controllers",
            &json!({"provinces": list, "neighbours": true}),
        )
        .ok()
    };
    let player = supply["player"]
        .as_str()
        .or_else(|| battles.as_ref().and_then(|b| b["player"].as_str()))
        .map(str::to_string);
    let mut h = history().lock().unwrap_or_else(|e| e.into_inner());
    let out = compose(
        hour,
        &rows,
        battles.as_ref(),
        controllers.as_ref(),
        player.as_deref(),
        &mut h,
    );
    let mut out = out;
    // per template the statistics its held equipment gives (hoi4_supply): what division roles are classed by
    out["template_stats"] = supply.get("template_stats").cloned().unwrap_or(Value::Null);
    Ok(out)
}

/// (pure but for the history it updates) the rows.
pub fn compose(
    hour: i32,
    rows: &[Value],
    battles: Option<&Value>,
    controllers: Option<&Value>,
    player: Option<&str>,
    hist: &mut HashMap<String, VecDeque<Look>>,
) -> Value {
    // division id -> (battle id, side, engaged, battle province)
    let mut fighting: HashMap<String, Value> = HashMap::new();
    if let Some(list) = battles.and_then(|b| b["list"].as_array()) {
        for b in list {
            for side in ["attacker", "defender"] {
                for (key, engaged) in [("engaged_ids", true), ("reserve_ids", false)] {
                    for id in b[side][key]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        fighting.insert(
                            id.to_string(),
                            json!({"battle": b["id"], "side": side, "engaged": engaged,
                                "province": b["province"], "hours": b["hours"]}),
                        );
                    }
                }
            }
        }
    }
    let ctl = controllers.map(|c| &c["controllers"]);
    let nb = controllers.map(|c| &c["neighbours"]);
    let mut seen_ids = BTreeSet::new();
    let mut out_rows = Vec::with_capacity(rows.len());
    let mut in_combat = 0usize;
    let mut foreign_contact = 0usize;
    for r in rows {
        let Some(id) = r["id"].as_str() else { continue };
        seen_ids.insert(id.to_string());
        let org = r["organisation_ratio"].as_f64();
        let str_ = r["hp_percent"].as_f64();
        let look = hist.entry(id.to_string()).or_default();
        if look.back().is_none_or(|l| l.0 != hour) {
            look.push_back((hour, org, str_));
        } else if let Some(last) = look.back_mut() {
            *last = (hour, org, str_);
        }
        while look.front().is_some_and(|l| hour - l.0 > KEEP_HOURS) {
            look.pop_front();
        }
        let trend = |pick: fn(&Look) -> Option<f64>, back: i32| -> Value {
            per_hour(look, hour, pick, back).map_or(Value::Null, |v| json!(v))
        };
        let combat = fighting.get(id).cloned().unwrap_or(Value::Null);
        if !combat.is_null() {
            in_combat += 1;
        }
        let neighbours: Value = match (r["province_id"].as_i64(), ctl, nb) {
            (Some(p), Some(ctl), Some(nb)) => {
                let mut foreign: BTreeMap<String, Vec<i64>> = BTreeMap::new();
                for q in nb[p.to_string()]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64)
                {
                    if let Some(t) = ctl[q.to_string()].as_str() {
                        if Some(t) != player {
                            foreign.entry(t.to_string()).or_default().push(q);
                        }
                    }
                }
                if !foreign.is_empty() {
                    foreign_contact += 1;
                }
                json!({"controller": ctl[p.to_string()], "foreign": foreign})
            }
            _ => Value::Null,
        };
        out_rows.push(json!({
            "id": id, "army": r["army"], "template": r["template"],
            "province": r["province_id"], "state": r["state_id"], "heading": r["heading_province"],
            "strength": str_, "organisation": r["organisation"], "organisation_ratio": org,
            "supply_percent": r["supply_percent"], "supply_band": r["supply_band"],
            "combat": combat,
            "trend": {
                "organisation_ratio_per_hour_1h": trend(|l| l.1, 1),
                "organisation_ratio_per_hour_6h": trend(|l| l.1, 6),
                "strength_per_hour_1h": trend(|l| l.2, 1),
                "strength_per_hour_6h": trend(|l| l.2, 6),
            },
            "neighbours": neighbours,
        }));
    }
    hist.retain(|k, _| seen_ids.contains(k));
    json!({
        "divisions": out_rows,
        "hour": hour,
        "in_combat": in_combat,
        "touching_foreign_ground": foreign_contact,
        "sources": {"rows": "hoi4_supply", "combat": if battles.is_some() { "hoi4_battles" } else { "unread" },
            "neighbours": if controllers.is_some() { "hoi4_province_controllers" } else { "unread" },
            "trend": "this section's own memory of earlier hours (per game hour; null until a division has an earlier hour)"},
    })
}

/// The change per game hour of `pick` from the oldest look within `back` hours to the look at `hour`.
fn per_hour(
    look: &VecDeque<Look>,
    hour: i32,
    pick: fn(&Look) -> Option<f64>,
    back: i32,
) -> Option<f64> {
    let now = look.back().filter(|l| l.0 == hour).and_then(pick)?;
    let then = look.iter().find(|l| hour - l.0 <= back && l.0 < hour)?;
    let dh = f64::from(hour - then.0);
    Some(((now - pick(then)?) / dh * 10_000.0).round() / 10_000.0)
}

/// The fields this section adds per division (for the contract and the tests).
pub fn fields() -> Map<String, Value> {
    let mut m = Map::new();
    for k in [
        "id",
        "army",
        "template",
        "province",
        "state",
        "heading",
        "strength",
        "organisation",
        "organisation_ratio",
        "supply_percent",
        "supply_band",
        "combat",
        "trend",
        "neighbours",
    ] {
        m.insert(k.into(), Value::Null);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_division_row_has_combat_trend_and_foreign_neighbours() {
        let rows = vec![
            json!({"id": "33:17", "army": "Nord", "province_id": 10, "state_id": 5,
            "hp_percent": 0.9, "organisation": 30.0, "organisation_ratio": 0.75, "supply_percent": 80.0}),
        ];
        let battles = json!({"list": [{"id": 7, "province": 11, "hours": 3,
            "attacker": {"engaged_ids": ["33:17"], "reserve_ids": []}, "defender": {"engaged_ids": ["9:1"]}}]});
        let ctl = json!({"controllers": {"10": "GER", "11": "POL", "12": "GER"}, "neighbours": {"10": [11, 12]}});
        let mut h = HashMap::new();
        let first = compose(100, &rows, Some(&battles), Some(&ctl), Some("GER"), &mut h);
        let d = &first["divisions"][0];
        assert_eq!(d["combat"]["battle"], 7);
        assert_eq!(d["combat"]["side"], "attacker");
        assert_eq!(d["combat"]["engaged"], true);
        assert_eq!(d["neighbours"]["foreign"]["POL"], json!([11]));
        assert_eq!(d["trend"]["organisation_ratio_per_hour_1h"], Value::Null);
        assert_eq!(first["in_combat"], 1);
        let rows2 = vec![
            json!({"id": "33:17", "province_id": 10, "hp_percent": 0.8, "organisation_ratio": 0.55}),
        ];
        let second = compose(101, &rows2, None, None, Some("GER"), &mut h);
        let t = &second["divisions"][0]["trend"];
        assert_eq!(t["organisation_ratio_per_hour_1h"], json!(-0.2));
        assert_eq!(t["strength_per_hour_1h"], json!(-0.1));
        assert_eq!(second["divisions"][0]["combat"], Value::Null);
        assert_eq!(second["sources"]["combat"], "unread");
        // a division gone is forgotten
        compose(102, &[], None, None, Some("GER"), &mut h);
        assert!(h.is_empty());
        assert_eq!(fields().len(), 14);
    }
}
