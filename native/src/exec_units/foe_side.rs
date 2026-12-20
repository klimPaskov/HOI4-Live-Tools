//! The side estimate before the first shot: what one of our divisions is worth against a foe's,
//! from both sides' divisions, as a player judges it. Our side and theirs come from the same
//! source so the comparison is like for like: `hoi4_sim op=side` per country (the templates our
//! own battles showed, else the country's history start order of battle, weighted by divisions,
//! each with history-start statistics). Nothing of an enemy's live state is read (FAIR: the
//! install's files and our own battles only). Our own divisions' real templates enter per division
//! through [`class_vs`] (held statistics against the foe's mix: armour against their piercing,
//! piercing against their armour). This war's battles then correct the value
//! (odds::side_value_by_battles), as before.
//!
//! Validation (c10/units/assess/val.py, 6,546 ended recorded battles, 98 runs): out of sample by
//! enemy and by whole runs the template value beats the width class, the force ratio and a
//! constant (Brier 0.078 / 0.069 against 0.133 / 0.107 for the width class; with this war's battles
//! 0.064 / 0.062 against 0.086 / 0.076).
use super::core_draft::{GameHour, Picture, DAY};
use super::odds::{self, Basis, SideFacts, SideValue};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The sim's side answers per country with the hour they came.
#[derive(Clone, Debug, Default)]
pub struct FoeBook {
    pub answers: BTreeMap<String, (GameHour, Value)>,
    /// the hour each country was last asked
    pub asked: BTreeMap<String, GameHour>,
    /// our tag (the last world read's) and the hour of the last decision rows
    pub player: Option<String>,
    pub row_hour: Option<GameHour>,
}

pub fn args(tag: &str) -> Value {
    json!({"op": "side", "country": tag})
}

/// The side read of several countries in one call (one battles read and one store write for all).
pub fn batch_args(tags: &[String]) -> Value {
    json!({"op": "side", "countries": tags})
}

/// The countries to assess this hour: us, every enemy at war and every land neighbour (before
/// the first shot); a country at war again once a game day (our battles show new templates), the
/// rest once. All of them in ONE read (a war hour asked up to 15 foes, one call each: ~1 s of the
/// picture for answers the sim computes in milliseconds); one country keeps the single form.
pub fn extra_reads(book: &FoeBook, pic: &Picture, player: Option<&str>) -> Vec<(String, Value)> {
    let tags = due(book, pic, player);
    match tags.len() {
        0 => Vec::new(),
        1 => vec![("hoi4_sim".to_string(), args(&tags[0]))],
        _ => vec![("hoi4_sim".to_string(), batch_args(&tags))],
    }
}

/// The countries due a side read this hour (sorted).
fn due(book: &FoeBook, pic: &Picture, player: Option<&str>) -> Vec<String> {
    let Some(wars) = pic.body("wars") else {
        return Vec::new();
    };
    let at_war: BTreeSet<String> = wars["wars"]["enemies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e.as_str().or(e["tag"].as_str()).map(str::to_string))
        .collect();
    let mut tags: BTreeSet<String> = at_war.clone();
    tags.extend(
        wars["borders"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| b["neighbour_tag"].as_str())
            .map(str::to_string),
    );
    tags.extend(player.map(str::to_string));
    tags.into_iter()
        .filter(|t| t.len() == 3)
        .filter(|t| match book.asked.get(t) {
            None => true,
            Some(h) => at_war.contains(t) && pic.hour - h >= DAY,
        })
        .collect()
}

/// Take this hour's side answers (an answer without templates still counts as asked).
pub fn absorb(book: &mut FoeBook, pic: &Picture) {
    for (k, v) in pic.extra.iter().filter(|(k, _)| k.starts_with("hoi4_sim ")) {
        let Ok(a) = serde_json::from_str::<Value>(&k["hoi4_sim ".len()..]) else {
            continue;
        };
        if a["op"].as_str() != Some("side") {
            continue;
        }
        // one country (`country`, the answer itself) or several (`countries`, each under `sides`)
        let one = a["country"].as_str().map(|t| (t, &**v));
        let many = a["countries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|t| (t, &v["sides"][t]));
        for (t, ans) in one.into_iter().chain(many) {
            book.asked.insert(t.to_string(), pic.hour);
            if ans["templates"].is_array() {
                book.answers.insert(t.to_string(), (pic.hour, ans.clone()));
            }
        }
    }
}

/// A country's divisions-weighted mix from its side answer; the basis is Estimated (files or
/// battles shown, never read live). None when no template resolved.
pub fn mix(answer: &Value) -> Option<SideFacts> {
    let rows: Vec<(f64, SideFacts)> = answer["templates"]
        .as_array()?
        .iter()
        .filter_map(|r| {
            Some((
                r["divisions"].as_f64().unwrap_or(1.0),
                SideFacts::from_stats(&r["stats"], Basis::Estimated)?,
            ))
        })
        .collect();
    SideFacts::mix(&rows)
}

/// Per foe: the side value from both mixes (neutral, basis "none", for a foe or a side the sim
/// did not answer), with this war's ended battles on top.
pub fn values(
    book: &FoeBook,
    player: Option<&str>,
    foes: &BTreeSet<String>,
    ended: &BTreeMap<String, Vec<(bool, f64)>>,
) -> BTreeMap<String, SideValue> {
    let ours = player
        .and_then(|p| book.answers.get(p))
        .and_then(|(_, a)| mix(a));
    foes.iter()
        .map(|t| {
            let theirs = book.answers.get(t).and_then(|(_, a)| mix(a));
            let prior = odds::side_value(ours.as_ref(), theirs.as_ref());
            let b = ended.get(t).map(Vec::as_slice).unwrap_or(&[]);
            (
                t.clone(),
                odds::side_value_by_battles(&prior, b, odds::SIDE_PRIOR_WEIGHT),
            )
        })
        .collect()
}

/// One of our divisions' class against a foe's mix: its held statistics over our line template's,
/// both against that mix. None when either statistic is missing (the template's class stands).
pub fn class_vs(div: Option<&Value>, line: Option<&Value>, foe: Option<&SideFacts>) -> Option<f64> {
    let d = SideFacts::from_stats(div?, Basis::Read)?;
    let l = SideFacts::from_stats(line?, Basis::Read)?;
    odds::class_against(&d, &l, foe?)
}

/// The decision row per foe: value, basis (read, estimated, none) with the battles counted, band
/// and what the estimate rests on.
pub fn rows(book: &FoeBook, values: &BTreeMap<String, SideValue>) -> Vec<Value> {
    values
        .iter()
        .map(|(t, v)| {
            let src = book.answers.get(t).map(|(h, a)| json!({"hour": h, "basis": a["basis"], "result": a["result"]}));
            json!({"kind": "side_value", "foe": t, "value": v.value, "basis": v.basis, "battles": v.battles,
                "band": [v.band.0, v.band.1], "source": src.unwrap_or(json!("UNKNOWN: no side answer; neutral value 1"))})
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// x: soft, hard, defence, breakthrough, organisation, hardness, armour, piercing
    fn tpl(name: &str, n: f64, x: [f64; 8]) -> Value {
        let [soft, hard, def, bt, org, hardness, armor, piercing] = x;
        json!({"template": name, "divisions": n, "basis": "files", "stats": {"soft_attack": soft, "hard_attack": hard,
            "defense": def, "breakthrough": bt, "organisation": org, "hardness": hardness, "armor": armor, "piercing": piercing}})
    }
    fn book(entries: &[(&str, Vec<Value>)]) -> FoeBook {
        let mut b = FoeBook::default();
        for (t, rows) in entries {
            b.answers.insert(
                t.to_string(),
                (0, json!({"basis": "files", "templates": rows})),
            );
        }
        b
    }

    /// Renamed countries: AAA fields line infantry, BBB the same infantry without piercing. Before
    /// any battle, a concentrated armoured group of AAA is clearly worth more against BBB than
    /// the same number of AAA's infantry; an unknown foe CCC gets the neutral value 1.
    #[test]
    fn armour_against_infantry_without_piercing_gets_clearly_better_odds_before_any_battle() {
        let inf = tpl("Line", 10.0, [30.0, 4.0, 60.0, 8.0, 30.0, 0.0, 0.0, 4.0]);
        let tank = tpl(
            "Armour",
            1.0,
            [40.0, 30.0, 30.0, 70.0, 25.0, 0.7, 40.0, 45.0],
        );
        let b = book(&[
            ("AAA", vec![inf.clone(), tank.clone()]),
            (
                "BBB",
                vec![tpl(
                    "Foot",
                    1.0,
                    [28.0, 3.0, 55.0, 7.0, 30.0, 0.0, 0.0, 3.0],
                )],
            ),
        ]);
        let foes: BTreeSet<String> = ["BBB".to_string(), "CCC".to_string()].into();
        let v = values(&b, Some("AAA"), &foes, &BTreeMap::new());
        assert_eq!(v["CCC"].value, 1.0);
        assert_eq!(v["CCC"].basis, "none");
        assert_eq!(v["BBB"].basis, "estimated");
        assert!(
            v["BBB"].value < 1.0 && v["BBB"].value > 0.5,
            "{:?}",
            v["BBB"]
        );
        let foe = mix(&b.answers["BBB"].1).unwrap();
        let class = class_vs(Some(&tank["stats"]), Some(&inf["stats"]), Some(&foe)).unwrap();
        assert!(class > 1.5, "armoured class {class}");
        // the odds of 10 armoured against 10 foes beat 10 infantry against the same foes
        let r = odds::GroundRules::vanilla().with_side(&v["BBB"]);
        let g = odds::Ground {
            frontage: 1.0,
            ..Default::default()
        };
        let foes_f = vec![odds::Fighter::infantry(); 10];
        let infantry = odds::closed_form(&vec![odds::Fighter::infantry(); 10], &foes_f, &g, &r);
        let armour = odds::closed_form(
            &vec![
                odds::Fighter {
                    class,
                    ..odds::Fighter::infantry()
                };
                10
            ],
            &foes_f,
            &g,
            &r,
        );
        assert!(
            armour.p > infantry.p + 0.15 && armour.ratio > 1.5 * infantry.ratio,
            "armour {armour:?} infantry {infantry:?}"
        );
        // an unknown enemy neither raises nor lowers the odds by fiat
        let unknown = odds::GroundRules::vanilla().with_side(&v["CCC"]);
        assert_eq!(unknown.foe_value, odds::GroundRules::vanilla().foe_value);
        // the row names value, basis and band
        let rows = rows(&b, &v);
        assert!(rows
            .iter()
            .any(|r| r["foe"] == "CCC" && r["source"].as_str().unwrap().starts_with("UNKNOWN")));
    }

    #[test]
    fn this_wars_battles_still_move_the_template_prior() {
        let inf = tpl("Line", 10.0, [30.0, 4.0, 60.0, 8.0, 30.0, 0.0, 0.0, 4.0]);
        let b = book(&[("AAA", vec![inf.clone()]), ("BBB", vec![inf])]);
        let foes: BTreeSet<String> = ["BBB".to_string()].into();
        let prior = values(&b, Some("AAA"), &foes, &BTreeMap::new())["BBB"].value;
        let won: BTreeMap<String, Vec<(bool, f64)>> =
            [("BBB".to_string(), vec![(true, 0.5); 10])].into();
        let after = values(&b, Some("AAA"), &foes, &won)["BBB"];
        assert!((prior - 1.0).abs() < 1e-9);
        assert!(after.value < prior && after.battles == 10, "{after:?}");
    }

    #[test]
    fn extra_reads_ask_us_and_every_neighbour_once_and_a_foe_at_war_daily() {
        let mut pic = Picture::default();
        pic.sections.insert(
            "wars".into(),
            super::super::core_draft::Section {
                body: std::sync::Arc::new(
                    json!({"wars": {"enemies": ["BBB"]}, "borders": [{"neighbour_tag": "DDD"}]}),
                ),
                ..Default::default()
            },
        );
        let mut b = FoeBook::default();
        let r = extra_reads(&b, &pic, Some("AAA"));
        let three: Vec<String> = ["AAA", "BBB", "DDD"]
            .iter()
            .map(|t| t.to_string())
            .collect();
        assert_eq!(
            r,
            vec![("hoi4_sim".to_string(), batch_args(&three))],
            "one read for the three"
        );
        let sides: serde_json::Map<String, Value> = three
            .iter()
            .map(|t| (t.clone(), json!({"templates": []})))
            .collect();
        pic.extra.insert(
            super::super::core_draft::extra_key(&r[0].0, &r[0].1),
            std::sync::Arc::new(json!({"sides": sides})),
        );
        absorb(&mut b, &pic);
        assert_eq!(
            b.asked.len(),
            3,
            "each country of the batch counts as asked"
        );
        pic.extra.clear();
        pic.hour += DAY;
        let again = extra_reads(&b, &pic, Some("AAA"));
        assert_eq!(again, vec![("hoi4_sim".to_string(), args("BBB"))]);
    }

    /// The batch read is the single reads in one call: a book that took one batch answer equals the
    /// book that took the same answers one country at a time (recordings carry both shapes).
    #[test]
    fn a_batch_answer_fills_the_book_exactly_as_one_read_per_country() {
        let ans = |t: &str| json!({"country": t, "basis": "files", "templates": [tpl(&format!("{t}-inf"), 4.0, [1.0, 0.5, 2.0, 1.0, 60.0, 0.1, 0.0, 4.0])]});
        let tags: Vec<String> = ["BBB", "CCC"].iter().map(|t| t.to_string()).collect();
        let key = |a: &Value| super::super::core_draft::extra_key("hoi4_sim", a);
        let mut single = Picture {
            hour: 100,
            ..Default::default()
        };
        for t in &tags {
            single
                .extra
                .insert(key(&args(t)), std::sync::Arc::new(ans(t)));
        }
        // a country the sim gave no templates for still counts as asked, in both shapes
        single.extra.insert(
            key(&args("EEE")),
            std::sync::Arc::new(json!({"country": "EEE", "basis": "none", "templates": "x"})),
        );
        let mut batch = Picture {
            hour: 100,
            ..Default::default()
        };
        let mut all = tags.clone();
        all.push("EEE".into());
        let sides: serde_json::Map<String, Value> = all
            .iter()
            .map(|t| {
                (
                    t.clone(),
                    if t == "EEE" {
                        json!({"country": "EEE", "basis": "none", "templates": "x"})
                    } else {
                        ans(t)
                    },
                )
            })
            .collect();
        batch.extra.insert(
            key(&batch_args(&all)),
            std::sync::Arc::new(json!({"sides": sides})),
        );
        let (mut a, mut b) = (FoeBook::default(), FoeBook::default());
        absorb(&mut a, &single);
        absorb(&mut b, &batch);
        assert_eq!(a.asked, b.asked);
        assert_eq!(a.answers, b.answers);
        assert_eq!(b.asked.len(), 3);
        assert!(!b.answers.contains_key("EEE"));
    }
}
