//! Template improvement by army experience: when the experience held pays for it, the fielded
//! template with the highest computed gain per experience point is changed into a better layout
//! (a variant of itself: only the changed battalions and companies are paid, never a template
//! from scratch).
//!
//! The candidates come from `hoi4_sim op=search` with the template as the incumbent: every layout
//! of one or two line battalion types our technologies unlock, support companies added by their
//! real gain per IC, scored in expected-value battles against the enemy templates our own battles
//! showed (`versus: "seen"`, FAIR) on the terrain mix of the battles we fight (each terrain's own
//! width), R = enemy organisation share lost / ours. A candidate is worth taking when its R beats
//! the incumbent's by `manage.template_gain.min_gain`, its frontage IC stays within
//! `ic_slack` of the incumbent's, and it fits the designer's columns. Its value is the R gained
//! times the divisions fielded on the template over the experience it costs (the designer's
//! prices: 5 per battalion changed, added or removed, 10 per support company added, 25 per column
//! added). Templates the plan's own `templates` rows build or upgrade are the plan's (priors) and
//! are not touched here. Each decision leaves a note with the alternatives and their values.
//!
//! Plan key `manage.template_gain` (all optional): {off, days (between evaluations, 7),
//! min_xp (25), min_gain (0.05), ic_slack (0.25), templates (most fielded considered, 3),
//! terrain (a key or {key: share} instead of the battles' mix)}.
use super::{list, text, GameHour, State, Tools, DAY};
use crate::error::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Rows a designer column holds.
const COLUMN_ROWS: usize = 5;
/// Columns of the designer.
const COLUMNS: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Params {
    pub days: i64,
    pub min_xp: f64,
    pub min_gain: f64,
    pub ic_slack: f64,
    pub templates: usize,
}

impl Params {
    fn from_plan(plan: &Value) -> Params {
        let gain_keys = &plan["manage"]["template_gain"];
        Params {
            days: gain_keys["days"].as_i64().filter(|d| *d > 0).unwrap_or(7),
            min_xp: gain_keys["min_xp"].as_f64().unwrap_or(25.0),
            min_gain: gain_keys["min_gain"].as_f64().unwrap_or(0.05),
            ic_slack: gain_keys["ic_slack"].as_f64().unwrap_or(0.25),
            templates: gain_keys["templates"].as_u64().map_or(3, |v| v as usize),
        }
    }
}

/// Battalion counts of a template read (`columns`) or a search layout (`regiments` {unit: n}).
fn counts_of_columns(cols: &Value) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for c in cols.as_array().into_iter().flatten() {
        for b in c.as_array().into_iter().flatten().filter_map(Value::as_str) {
            *out.entry(b.to_string()).or_default() += 1;
        }
    }
    out
}

fn counts_of_layout(regs: &Value) -> BTreeMap<String, usize> {
    regs.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_u64()? as usize)))
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// The designer columns for battalion counts: each battalion type in its own columns of up to
/// five; None when more columns than the designer has are needed.
pub(super) fn columns(counts: &BTreeMap<String, usize>) -> Option<Vec<Vec<String>>> {
    let mut cols = Vec::new();
    for (k, n) in counts {
        let mut left = *n;
        while left > 0 {
            let take = left.min(COLUMN_ROWS);
            cols.push(vec![k.clone(); take]);
            left -= take;
        }
    }
    (cols.len() <= COLUMNS && !cols.is_empty()).then_some(cols)
}

/// Army experience the change from `have` to `want` costs (the designer's prices).
pub(super) fn xp_cost(
    have: &BTreeMap<String, usize>,
    have_support: &[String],
    have_columns: usize,
    want: &BTreeMap<String, usize>,
    want_support: &[String],
    want_columns: usize,
) -> f64 {
    let mut keys: Vec<&String> = have.keys().chain(want.keys()).collect();
    keys.sort();
    keys.dedup();
    let (mut added, mut removed) = (0, 0);
    for k in keys {
        let (h, w) = (
            have.get(k).copied().unwrap_or(0),
            want.get(k).copied().unwrap_or(0),
        );
        added += w.saturating_sub(h);
        removed += h.saturating_sub(w);
    }
    let support_added = want_support
        .iter()
        .filter(|s| !have_support.contains(s))
        .count();
    5.0 * added.max(removed) as f64
        + 10.0 * support_added as f64
        + 25.0 * want_columns.saturating_sub(have_columns) as f64
}

/// One weighed candidate.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Choice {
    pub template: String,
    pub columns: Vec<Vec<String>>,
    pub support: Vec<String>,
    pub r_gain: f64,
    pub xp: f64,
    pub value: f64,
    pub why: String,
}

/// The candidates of one search answer for `template` (its read row), weighed; best first.
pub(super) fn weigh(row: &Value, search: &Value, p: &Params) -> Vec<Choice> {
    let name = text(&row["template"]).to_string();
    let divisions = row["divisions_using_template"].as_f64().unwrap_or(0.0);
    let (Some(r0), Some(ic0)) = (
        search["incumbent"]["r"].as_f64(),
        search["incumbent"]["frontage_ic"].as_f64(),
    ) else {
        return Vec::new();
    };
    let have = counts_of_columns(&row["columns"]);
    let have_support: Vec<String> = list(row, "support")
        .iter()
        .filter_map(|s| s.as_str().map(str::to_string))
        .collect();
    let have_columns = row["columns"].as_array().map_or(0, Vec::len);
    let mut out = Vec::new();
    for c in list(search, "candidates") {
        let (Some(r), Some(ic)) = (c["r"].as_f64(), c["frontage_ic"].as_f64()) else {
            continue;
        };
        let want = counts_of_layout(&c["layout"]["regiments"]);
        let Some(cols) = columns(&want) else { continue };
        let support: Vec<String> = list(&c["layout"], "support")
            .iter()
            .filter_map(|s| s.as_str().map(str::to_string))
            .collect();
        if want == have
            && support.iter().all(|s| have_support.contains(s))
            && support.len() == have_support.len()
        {
            continue;
        }
        if r < r0 * (1.0 + p.min_gain) || ic > ic0 * (1.0 + p.ic_slack) {
            continue;
        }
        let xp = xp_cost(
            &have,
            &have_support,
            have_columns,
            &want,
            &support,
            cols.len(),
        )
        .max(5.0);
        let r_gain = r - r0;
        out.push(Choice {
            template: name.clone(),
            columns: cols,
            support,
            r_gain,
            xp,
            value: r_gain * divisions.max(1.0) / xp,
            why: format!("R {r0:.3} -> {r:.3} at frontage IC {ic0:.0} -> {ic:.0}, {divisions:.0} division(s), {xp:.0} army experience"),
        });
    }
    out.sort_by(|a, b| b.value.total_cmp(&a.value));
    out
}

/// The terrain mix of the battles we fight now ({terrain: share}), or the plan's.
fn terrain_mix(tools: &dyn Tools, plan: &Value) -> Value {
    let t = &plan["manage"]["template_gain"]["terrain"];
    if !t.is_null() {
        return t.clone();
    }
    let mut n: BTreeMap<String, f64> = BTreeMap::new();
    if let Ok(b) = tools.call("hoi4_battles", &json!({"divisions": false})) {
        for x in list(&b, "list") {
            if let Some(k) = x["terrain"].as_str() {
                *n.entry(k.to_string()).or_default() += 1.0;
            }
        }
    }
    let total: f64 = n.values().sum();
    if total <= 0.0 {
        return json!("plains");
    }
    Value::Object(
        n.into_iter()
            .map(|(k, v)| (k, json!(v / total)))
            .collect::<Map<_, _>>(),
    )
}

/// The rule (called first by the templates lane): at most one edit per evaluation.
pub(super) fn step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let gain_cfg = &plan["manage"]["template_gain"];
    if gain_cfg["off"] == json!(true)
        || plan["manage"]["template_gain"] == json!(false)
        || state.skipped(now, "tgain", "x")
    {
        return Ok(None);
    }
    let p = Params::from_plan(plan);
    state.skip(now, "tgain", "x", p.days * DAY);
    let xp = tools
        .call("hoi4_doctrines", &json!({}))
        .ok()
        .and_then(|d| d["experience"]["army"]["value"].as_f64());
    let Some(xp) = xp.filter(|x| *x >= p.min_xp) else {
        super::plan_manage::note(state, "template_gain", format!("army experience {xp:?} below {} (manage.template_gain.min_xp): no template change weighed", p.min_xp));
        return Ok(None);
    };
    let Ok(read) = tools.call("hoi4_template_get", &json!({})) else {
        return Ok(None);
    };
    // the plan's own template rows own their templates
    let planned: Vec<String> = list(plan, "templates")
        .iter()
        .flat_map(|e| [text(&e["name"]).to_string(), text(&e["base"]).to_string()])
        .filter(|s| !s.is_empty())
        .collect();
    let mut rows: Vec<&Value> = list(&read, "templates")
        .iter()
        .filter(|r| r["divisions_using_template"].as_u64().unwrap_or(0) > 0)
        .filter(|r| !planned.iter().any(|n| n == text(&r["template"])))
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r["divisions_using_template"].as_u64().unwrap_or(0)));
    let terrain = terrain_mix(tools, plan);
    let mut all: Vec<Choice> = Vec::new();
    let mut faults = Vec::new();
    for row in rows.into_iter().take(p.templates) {
        let name = text(&row["template"]);
        let args = json!({"op": "search", "incumbent": name, "versus": "seen", "role": "attack",
            "terrain": terrain, "top": 8, "detail": true, "record": false});
        match tools.call("hoi4_sim", &args) {
            Ok(s) => all.extend(weigh(row, &s, &p)),
            Err(e) => faults.push(format!("{name}: {}", e.code)),
        }
    }
    // a layout that needs a unit the designer refused as not offered is not sent again: the next
    // best layout is weighed instead (a live bed sent the same Panzer-Division layout with
    // fire_support five times, refused each time)
    let refused: Vec<String> = all
        .iter()
        .flat_map(|c| c.support.iter().chain(c.columns.iter().flatten()))
        .filter(|u| state.skipped(now, "tgain_no", u))
        .cloned()
        .collect::<std::collections::BTreeSet<String>>()
        .into_iter()
        .collect();
    all.retain(|c| {
        !c.support
            .iter()
            .chain(c.columns.iter().flatten())
            .any(|u| refused.contains(u))
    });
    all.sort_by(|a, b| b.value.total_cmp(&a.value));
    let affordable: Vec<&Choice> = all.iter().filter(|o| o.xp <= xp).collect();
    let alternatives: Vec<String> = all
        .iter()
        .take(4)
        .map(|o| format!("{} ({:.4}/xp: {})", o.template, o.value, o.why))
        .collect();
    let Some(best) = affordable.first() else {
        super::plan_manage::note(
            state,
            "template_gain",
            format!(
                "no affordable improvement ({xp:.0} army experience held); weighed: [{}]{}",
                alternatives.join("; "),
                if faults.is_empty() {
                    String::new()
                } else {
                    format!("; sim refused: {}", faults.join(", "))
                }
            ),
        );
        return Ok(None);
    };
    // the companies the template already has keep their rows (the designer fills the support
    // column row by row and refuses a company already used in another row)
    let have: Vec<String> = list(&read, "templates")
        .iter()
        .find(|r| text(&r["template"]) == best.template)
        .map(|r| {
            list(r, "support")
                .iter()
                .map(|s| text(s).to_string())
                .collect()
        })
        .unwrap_or_default();
    let support = support_in_place(&have, &best.support);
    let args = json!({"template": best.template, "regiments": best.columns, "support": support, "allow_in_use": true});
    let mut refused_note = String::new();
    let (ok, why) = state.act(tools, lease, "hoi4_template_edit", args, "tg")?;
    if !ok && super::plan_military::code(&why) == "unit_not_unlocked" {
        // the unit the designer does not offer: every layout needing it is left out for 30 game
        // days (its technology or the template changes meanwhile) and the next best is weighed
        // within hours, never the same layout again
        if let Some(unit) = why
            .split(" is not offered")
            .next()
            .and_then(|w| w.split_whitespace().last())
        {
            state.skip(now, "tgain_no", unit, 30 * DAY);
            refused_note = format!("; {unit} is not offered by the designer: layouts with it are left out for 30 days and the next best is weighed");
        }
        state.skip(now, "tgain", "x", 6);
    }
    if !ok {
        // a window over the screen: weighed again within hours
        if matches!(
            super::plan_military::code(&why),
            "events_open"
                | "input_busy"
                | "ui_blocked"
                | "selection_lost"
                | "input_readback_failed"
        ) {
            state.skip(now, "tgain", "x", 6);
        }
    }
    super::plan_manage::note(state, "template_gain", format!(
        "chosen {}: {} (value {:.4} R per experience point x divisions); alternatives: [{}]; {ok} {why}{refused_note}{}",
        best.template, best.why, best.value, alternatives.join("; "),
        if refused.is_empty() { String::new() } else { format!("; left out (not offered by the designer): {}", refused.join(", ")) }));
    Ok(Some(format!("template gain {}: {ok} {why}", best.template)))
}

/// `want` with the companies `have` already holds in the rows they stand in, the others in the
/// rows left, in `want`'s order.
pub(super) fn support_in_place(have: &[String], want: &[String]) -> Vec<String> {
    let mut out: Vec<Option<String>> = vec![None; want.len()];
    let mut placed: Vec<&String> = Vec::new();
    for (i, h) in have.iter().enumerate() {
        if i < out.len() && want.contains(h) && !placed.contains(&h) {
            out[i] = Some(h.clone());
            placed.push(h);
        }
    }
    let mut rest = want.iter().filter(|w| !placed.contains(w));
    out.into_iter()
        .map(|o| o.or_else(|| rest.next().cloned()).unwrap_or_default())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_company_the_template_has_keeps_its_row() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            support_in_place(
                &s(&["engineer", "fire_support"]),
                &s(&["fire_support", "engineer", "recon"])
            ),
            s(&["engineer", "fire_support", "recon"])
        );
        assert_eq!(
            support_in_place(&s(&["recon", "engineer"]), &s(&["engineer"])),
            s(&["engineer"])
        );
        assert_eq!(support_in_place(&s(&[]), &s(&["a", "b"])), s(&["a", "b"]));
    }

    #[test]
    fn columns_fit_the_designer() {
        let c: BTreeMap<String, usize> = [
            ("infantry".to_string(), 7),
            ("artillery_brigade".to_string(), 2),
        ]
        .into();
        let cols = columns(&c).unwrap();
        assert_eq!(cols.len(), 3);
        let big: BTreeMap<String, usize> = [("infantry".to_string(), 30)].into();
        assert!(columns(&big).is_none());
    }

    #[test]
    fn experience_is_the_change_only() {
        let have: BTreeMap<String, usize> = [
            ("motorized".to_string(), 4),
            ("medium_armor".to_string(), 4),
        ]
        .into();
        let want: BTreeMap<String, usize> = [
            ("motorized".to_string(), 3),
            ("medium_armor".to_string(), 5),
        ]
        .into();
        let s = vec!["engineer".to_string()];
        // one battalion replaced (5) + one support company added (10)
        assert_eq!(xp_cost(&have, &[], 2, &want, &s, 2), 15.0);
    }

    #[test]
    fn the_best_gain_per_experience_is_first_and_worse_layouts_are_dropped() {
        let row = json!({"template": "Pz", "divisions_using_template": 6,
            "columns": [["motorized","motorized"],["medium_armor","medium_armor"]], "support": []});
        let search = json!({"incumbent": {"r": 1.0, "frontage_ic": 100.0},
            "candidates": [
                {"r": 1.2, "frontage_ic": 105.0, "layout": {"regiments": {"motorized": 2, "medium_armor": 2}, "support": ["engineer"]}},
                {"r": 1.5, "frontage_ic": 120.0, "layout": {"regiments": {"motorized": 1, "medium_armor": 4}, "support": []}},
                {"r": 0.9, "frontage_ic": 80.0, "layout": {"regiments": {"motorized": 4}, "support": []}},
                {"r": 3.0, "frontage_ic": 400.0, "layout": {"regiments": {"medium_armor": 6}, "support": []}}]});
        let w = weigh(&row, &search, &Params::from_plan(&json!({})));
        assert_eq!(w.len(), 2, "worse R and too costly IC are dropped");
        // engineer: +0.2 R x 6 / 10 xp = 0.12; armour: +0.5 x 6 / 10 = 0.3
        assert_eq!(w[0].support, Vec::<String>::new());
        assert!((w[0].value - 0.3).abs() < 1e-9);
    }
}
