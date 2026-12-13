//! Division management: which fielded formations are worth keeping, which should be converted
//! to a better layout in place, and which disbanded so their equipment and manpower refill the
//! divisions that fight (owner, 23 Nov 2026: "weak or unnecessary formations ... disbanding and
//! reallocating their equipment and manpower to better units. However, the agent should
//! evaluate whether a division is actually useful before disbanding it").
//!
//! The judgement reads `hoi4_template_get` (a pure memory read: width, composition, equipment
//! need and the summed equipment stats of every own template with its division count) and
//! compares each fielded template with the plan's own templates (`training[].template`,
//! `templates[].name`; with none of them fielded, the template most divisions use). A template is
//! weak when
//!   - it is small: less than half the width of its reference. Each division takes a place in
//!     the combat and the stacking limit and a slot in an army, and splits what a battle can
//!     put into the width, so two small ones fight worse than one full one (game fact:
//!     COMBAT_STACKING_* and the combat width rules); or
//!   - it uses the width worse in both ways that matter: less defence AND less attack per width
//!     than its reference, from the exact division statistics `hoi4_sim op=division` computes
//!     from the loaded files with our held equipment, technologies and doctrines (the
//!     equipment-stat estimate of hoi4_template_get, validated:false, is no longer used; a
//!     template the sim cannot answer is judged by width alone).
//!
//! A weak template whose combat battalion kinds the reference also has is CONVERTED in place
//! (`hoi4_template_edit allow_in_use`): its divisions keep their men, the battalions the two
//! share and most of their experience (land.md A16: experience is lost per changed battalion,
//! nothing for an unchanged one), and the game reorganises them at the new layout. Any other
//! weak template is DISBANDED through the `disband` rule (own land, never overseas or in a
//! pocket, bounded by `disband.max`): its equipment and manpower go back to the pool the
//! fighting divisions draw from (L11: home divisions disbanded took the front from 30% to 100%
//! equipment). A template the plan names in `formations.keep` (a role the numbers do not show:
//! mountain, marine, garrison duty, a coming landing) is never judged; one the plan upgrades
//! itself (`templates[].base`) is left to that entry.
//!
//! Plan key (OFF unless set, never run in the game yet):
//!   formations  {"act": true, "keep": ["Gebirgs-Division", ..], "when": predicate}
//! Without `act` the judgement still feeds the omissions row `weak_formation_fielded`.
use super::{list, strings, text, GameHour, State, Tools, DAY};
use crate::error::Result;
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    Convert,
    Disband,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Verdict {
    pub template: String,
    pub divisions: u64,
    pub action: Action,
    pub reference: String,
    pub why: String,
}

/// Battalion kinds that make a template mobile; any armour kind makes it armour.
const MOBILE: &[&str] = &[
    "motorized",
    "mechanized",
    "amphibious_mechanized",
    "cavalry",
    "camelry",
    "motorcycle",
];

fn family(row: &Value) -> &'static str {
    let kinds = kinds(row);
    if kinds.iter().any(|k| k.contains("armor")) {
        "armour"
    } else if kinds.iter().any(|k| MOBILE.contains(&k.as_str())) {
        "mobile"
    } else {
        "foot"
    }
}

fn kinds(row: &Value) -> BTreeSet<String> {
    row["composition"]
        .as_object()
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

fn width(row: &Value) -> f64 {
    row["totals"]["width"].as_f64().unwrap_or(0.0)
}

/// (defence, attack) per width from the exact division statistics (`division_stats`, added by
/// [`with_exact_stats`] from hoi4_sim); None without them.
fn per_width(row: &Value) -> Option<(f64, f64)> {
    let w = width(row);
    let st = &row["division_stats"];
    if w <= 0.0 || !st.is_object() {
        return None;
    }
    let get = |k: &str| st[k].as_f64().unwrap_or(0.0);
    Some((
        get("defense") / w,
        (get("soft_attack") + get("hard_attack")) / w,
    ))
}

fn used(row: &Value) -> u64 {
    row["divisions_using_template"].as_u64().unwrap_or(0)
}

/// The plan's own template names: what it trains and the templates it designs.
pub(super) fn plan_templates(plan: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for t in list(plan, "training") {
        if let Some(n) = t["template"].as_str() {
            out.insert(n.to_string());
        }
    }
    for t in list(plan, "templates") {
        if let Some(n) = t["name"].as_str() {
            out.insert(n.to_string());
        }
    }
    out
}

/// Templates the plan keeps whatever the numbers say, and those a `templates[]` entry upgrades.
fn protected(plan: &Value) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = strings(&plan["formations"], "keep").into_iter().collect();
    for t in list(plan, "templates") {
        if let Some(n) = t["base"].as_str() {
            out.insert(n.to_string());
        }
    }
    out
}

/// The verdicts on a `hoi4_template_get` read; pure. Empty when nothing to compare with.
pub(super) fn weak_templates(read: &Value, plan: &Value) -> Vec<Verdict> {
    let rows = list(read, "templates");
    let named = plan_templates(plan);
    let keep = protected(plan);
    let mut refs: Vec<&Value> = rows
        .iter()
        .filter(|r| named.contains(text(&r["template"])) && width(r) > 0.0)
        .collect();
    if refs.is_empty() {
        // no plan template exists yet: the backbone (most divisions) is the reference
        if let Some(r) = rows
            .iter()
            .filter(|r| width(r) > 0.0)
            .max_by_key(|r| used(r))
        {
            refs.push(r);
        }
    }
    if refs.is_empty() {
        return Vec::new();
    }
    let score = |r: &Value| per_width(r).map_or(0.0, |(d, a)| d + a);
    let mut out = Vec::new();
    for row in rows {
        let name = text(&row["template"]);
        if used(row) == 0
            || keep.contains(name)
            || refs.iter().any(|r| text(&r["template"]) == name)
            || width(row) <= 0.0
        {
            continue;
        }
        let fam = family(row);
        let reference = refs
            .iter()
            .filter(|r| family(r) == fam)
            .max_by(|a, b| score(a).total_cmp(&score(b)))
            .or_else(|| refs.iter().max_by(|a, b| score(a).total_cmp(&score(b))))
            .copied()
            .unwrap_or(refs[0]);
        let rname = text(&reference["template"]);
        let (w, rw) = (width(row), width(reference));
        let mut why = Vec::new();
        if w * 2.0 < rw {
            why.push(format!(
                "small: width {w:.0} against {rname}'s {rw:.0} (each division takes a place in \
                 combat, in the stacking limit and in an army)"
            ));
        }
        if let (Some((d, a)), Some((rd, ra))) = (per_width(row), per_width(reference)) {
            if d < rd && a < ra {
                why.push(format!(
                    "uses its width worse: defence {d:.1} and attack {a:.1} per width against \
                     {rd:.1} and {ra:.1} (exact, hoi4_sim {} against {})",
                    text(&row["division_record"]),
                    text(&reference["division_record"])
                ));
            }
        }
        if why.is_empty() {
            continue;
        }
        let action = if family(reference) == fam && kinds(row).is_subset(&kinds(reference)) {
            Action::Convert
        } else {
            Action::Disband
        };
        out.push(Verdict {
            template: name.to_string(),
            divisions: used(row),
            action,
            reference: rname.to_string(),
            why: why.join("; "),
        });
    }
    out
}

/// The template read with each fielded template's exact statistics from `hoi4_sim op=division`
/// (`division_stats`, `division_record`), computed from the loaded files with our held
/// equipment, technologies and doctrines. A template the sim refuses keeps no statistics (it is
/// then judged by width alone) and its reason is returned for the note.
pub(super) fn with_exact_stats(tools: &dyn Tools, read: &Value) -> (Value, Vec<String>) {
    let mut out = read.clone();
    let mut faults = Vec::new();
    if let Some(rows) = out["templates"].as_array_mut() {
        for row in rows.iter_mut().filter(|r| used(r) > 0 && width(r) > 0.0) {
            match tools.call(
                "hoi4_sim",
                &json!({"op": "division", "template": row.clone(), "detail": true}),
            ) {
                Ok(a) if a["stats"].is_object() => {
                    row["division_stats"] = a["stats"].clone();
                    row["division_record"] = a["record"].clone();
                }
                Ok(_) => faults.push(format!("{}: no statistics", text(&row["template"]))),
                Err(e) => faults.push(format!("{}: {}", text(&row["template"]), e.code)),
            }
        }
    }
    (out, faults)
}

/// The armour check of the fielded templates against the enemy our own battles have shown
/// (`hoi4_sim` versus "seen": the enemy templates of our battles resolved from their history
/// files, FAIR): one call per template that matters (the main template, by divisions, and every
/// armoured one), then [`gap_rows`]. Empty while nothing seen resolves.
pub(super) fn armour_gap(tools: &dyn Tools, read: &Value) -> Vec<String> {
    let fielded: Vec<&Value> = list(read, "templates")
        .iter()
        .filter(|r| used(r) > 0 && width(r) > 0.0)
        .collect();
    let main = fielded
        .iter()
        .max_by_key(|r| used(r))
        .map(|r| text(&r["template"]).to_string());
    let mut answers = Vec::new();
    for r in fielded {
        let name = text(&r["template"]).to_string();
        let armoured = r["division_stats"]["armor"]
            .as_f64()
            .is_some_and(|a| a > 0.0);
        if Some(&name) != main.as_ref() && !armoured {
            continue;
        }
        let Ok(a) = tools.call(
            "hoi4_sim",
            &json!({"op": "division", "template": r.clone(), "versus": "seen", "detail": true, "record": false}),
        ) else {
            // nothing seen yet (or no files): no row
            return Vec::new();
        };
        answers.push((
            name,
            used(r),
            a["stats"]["versus"].clone(),
            a["record"].clone(),
        ));
    }
    gap_rows(main.as_deref(), &answers)
}

/// The rows of the armour check; pure. The main template loses damage when its piercing tier
/// against the largest armour seen is below full; an armoured template loses its armour when the
/// largest piercing seen reaches full damage against it. Each row names the cheapest fixes hoi4_sim
/// found in the files.
pub(super) fn gap_rows(main: Option<&str>, answers: &[(String, u64, Value, Value)]) -> Vec<String> {
    let mut out = Vec::new();
    for (name, n, v, rec) in answers {
        let (Some(ot), Some(tt), Some(full)) = (
            v["our_tier"].as_f64(),
            v["their_tier"].as_f64(),
            v["full"].as_f64(),
        ) else {
            continue;
        };
        if Some(name.as_str()) == main && ot < full {
            let fixes: Vec<String> = list(v, "fixes")
                .iter()
                .map(|f| {
                    format!(
                        "{} (piercing {}, tier {}, IC {:+.1} per division)",
                        text(&f["change"]),
                        f["piercing"],
                        f["tier"],
                        f["ic_added"].as_f64().unwrap_or(0.0)
                    )
                })
                .collect();
            out.push(format!(
                "{name} ({n} divisions): piercing {} against armour {} of {}: {ot} of our damage{} (hoi4_sim {})",
                v["our_piercing"],
                v["enemy_armor"],
                text(&v["enemy_armor_from"]),
                if fixes.is_empty() {
                    "; no fix in the unlocked units or the next guns: research or design a gun".to_string()
                } else {
                    format!("; cheapest fixes: {}", fixes.join("; "))
                },
                text(rec)
            ));
        }
        if v["our_armor"].as_f64().is_some_and(|a| a > 0.0) && tt >= full {
            out.push(format!(
                "{name} ({n} divisions): armour {} is pierced by {} of {}: its armour bonus is lost; a heavier hull or armour upgrade (hoi4_sim {})",
                v["our_armor"],
                v["enemy_piercing"],
                text(&v["enemy_piercing_from"]),
                text(rec)
            ));
        }
    }
    out
}

/// One line per verdict for notes and the omissions row.
pub(super) fn describe(v: &Verdict) -> String {
    match v.action {
        Action::Convert => format!(
            "{} ({} div): convert in place to {}'s layout (hoi4_template_edit allow_in_use): {}",
            v.template, v.divisions, v.reference, v.why
        ),
        Action::Disband => format!(
            "{} ({} div): disband for equipment and manpower (hoi4_division_disband): {}",
            v.template, v.divisions, v.why
        ),
    }
}

/// The columns and support of a template row as `hoi4_template_edit` takes them.
fn layout(row: &Value) -> (Vec<Vec<String>>, Vec<String>) {
    let columns = list(row, "columns")
        .iter()
        .map(|c| {
            c.as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect::<Vec<_>>()
        })
        .filter(|c| !c.is_empty())
        .collect();
    let support = strings(row, "support");
    (columns, support)
}

/// Tries before a conversion the game keeps refusing (experience short, designer refusal) is
/// left; the rule's note keeps naming it, so the player or a plan revision (`formations.keep`,
/// a `templates[]` entry) decides instead.
const CONVERT_TRIES: u64 = 3;

/// `formations.act`: one conversion per tick, then the disband rule with the weak templates
/// added to `disband.templates`. Reads once a game week.
pub(super) fn formations_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let cfg = &plan["formations"];
    if cfg["act"] != json!(true) {
        super::plan_manage::note(
            state,
            "formations",
            "formations.act is off: weak templates are named, never converted or disbanded",
        );
        return Ok(None);
    }
    if state.skipped(now, "formations", "read") {
        return Ok(None);
    }
    if !cfg["when"].is_null() && !super::judge(state, tools, &cfg["when"], now).is_true() {
        super::plan_manage::note(
            state,
            "formations",
            format!("waits for formations.when ({})", cfg["when"]),
        );
        state.skip(now, "formations", "read", DAY);
        return Ok(None);
    }
    let read = tools.call("hoi4_template_get", &json!({}))?;
    let (read, faults) = with_exact_stats(tools, &read);
    if !faults.is_empty() {
        super::plan_manage::note(
            state,
            "formations_stats",
            format!(
                "hoi4_sim gave no statistics (judged by width only): {}",
                faults.join("; ")
            ),
        );
    }
    let verdicts = weak_templates(&read, plan);
    if verdicts.is_empty() {
        state.skip(now, "formations", "read", 7 * DAY);
        super::plan_manage::note(state, "formations", "every fielded template is kept");
        return Ok(None);
    }
    super::plan_manage::note(
        state,
        "formations",
        verdicts.iter().map(describe).collect::<Vec<_>>().join("; "),
    );
    for v in verdicts.iter().filter(|v| v.action == Action::Convert) {
        let key = format!("formconv:{}:", v.template);
        let tries = state.done.keys().filter(|k| k.starts_with(&key)).count() as u64;
        if tries >= CONVERT_TRIES || state.skipped(now, "formconv", &v.template) {
            continue;
        }
        let Some(reference) = list(&read, "templates")
            .iter()
            .find(|r| text(&r["template"]) == v.reference)
        else {
            continue;
        };
        let (regiments, support) = layout(reference);
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_template_edit",
            json!({"template": v.template, "regiments": regiments, "support": support,
                "allow_in_use": true}),
            "fc",
        )?;
        if !ok {
            state.done.insert(format!("{key}{tries}"), now);
            state.skip(now, "formconv", &v.template, 14 * DAY);
        } else {
            state.skip(now, "formations", "read", DAY);
        }
        return Ok(Some(format!(
            "formation {} converted to {}'s layout: {ok} {why}",
            v.template, v.reference
        )));
    }
    let gone: Vec<String> = verdicts
        .iter()
        .filter(|v| v.action == Action::Disband)
        .map(|v| v.template.clone())
        .collect();
    if gone.is_empty() {
        state.skip(now, "formations", "read", 7 * DAY);
        return Ok(None);
    }
    let mut with = plan.clone();
    if !with["disband"].is_object() {
        with["disband"] = json!({});
    }
    let mut templates = strings(&with["disband"], "templates");
    for t in gone {
        if !templates.contains(&t) {
            templates.push(t);
        }
    }
    with["disband"]["templates"] = json!(templates);
    let out = super::disband_step(state, tools, &with, lease, now)?;
    if out.is_none() {
        state.skip(now, "formations", "read", 7 * DAY);
        // the verdicts with the disband rule's own reason for leaving them (t1939n, 27 Nov 2026:
        // the row repeated "disband" for 150 days and never said why nothing was disbanded)
        let why = super::plan_manage::note_of(state, "disband")
            .unwrap_or("the disband rule wrote no reason")
            .to_string();
        let verdicts = verdicts.iter().map(describe).collect::<Vec<_>>().join("; ");
        super::plan_manage::note(state, "formations", format!("{verdicts}; disband: {why}"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, n: u64, comp: &[(&str, u64)], w: f64, def: f64, atk: f64) -> Value {
        let composition: serde_json::Map<String, Value> = comp
            .iter()
            .map(|(k, v)| (k.to_string(), json!(v)))
            .collect();
        let columns: Vec<Vec<&str>> = comp
            .iter()
            .flat_map(|(k, v)| std::iter::repeat_n(*k, *v as usize))
            .collect::<Vec<_>>()
            .chunks(3)
            .map(<[&str]>::to_vec)
            .collect();
        json!({"template": name, "divisions_using_template": n, "composition": composition,
            "columns": columns, "support": ["engineer", "artillery"],
            "totals": {"width": w},
            "division_stats": {"defense": def, "soft_attack": atk, "hard_attack": 0.0},
            "division_record": format!("d-{name}")})
    }

    fn germany() -> Value {
        json!({"templates": [
            row("Infanterie-Division", 92, &[("infantry", 9)], 18.0, 360.0, 90.0),
            row("Panzer-Division (M)", 19, &[("medium_armor", 3), ("motorized", 6)], 24.0, 300.0, 300.0),
            row("Panzer-Division", 5, &[("light_armor", 4), ("motorized", 2)], 14.0, 150.0, 120.0),
            row("Sicherungs-Division", 10, &[("infantry", 9)], 18.0, 300.0, 70.0),
            row("Kavallerie-Brigade", 1, &[("cavalry", 4)], 8.0, 160.0, 40.0),
            row("Gebirgs-Brigade", 1, &[("mountaineers", 6)], 12.0, 250.0, 60.0),
            row("Spare", 0, &[("infantry", 2)], 4.0, 1.0, 1.0),
        ]})
    }

    fn plan() -> Value {
        json!({"training": [{"template": "Infanterie-Division"}, {"template": "Panzer-Division (M)"}],
            "formations": {"keep": ["Gebirgs-Brigade"]}})
    }

    #[test]
    fn weak_templates_are_converted_when_the_reference_shares_their_battalions_else_disbanded() {
        let v = weak_templates(&germany(), &plan());
        let by = |n: &str| v.iter().find(|x| x.template == n).cloned();
        // same 9 infantry battalions, less per width: converted in place
        let s = by("Sicherungs-Division").unwrap();
        assert_eq!(s.action, Action::Convert);
        assert_eq!(s.reference, "Infanterie-Division");
        // light tanks are not in the medium panzer layout: disbanded for their equipment
        let p = by("Panzer-Division").unwrap();
        assert_eq!(p.action, Action::Disband);
        assert_eq!(p.reference, "Panzer-Division (M)");
        // a brigade under half the reference width
        let k = by("Kavallerie-Brigade").unwrap();
        assert!(k.why.starts_with("small"), "{}", k.why);
        // kept by the plan, unused, and the references themselves are never judged
        assert!(by("Gebirgs-Brigade").is_none());
        assert!(by("Spare").is_none());
        assert!(by("Infanterie-Division").is_none() && by("Panzer-Division (M)").is_none());
    }

    #[test]
    fn a_template_as_good_per_width_is_kept_and_no_plan_template_means_the_backbone_is_the_reference(
    ) {
        let read = json!({"templates": [
            row("Line", 40, &[("infantry", 9)], 18.0, 360.0, 90.0),
            row("Austrian", 7, &[("infantry", 9)], 18.0, 380.0, 80.0),
        ]});
        // more defence, less attack per width: not worse in both, kept
        assert!(weak_templates(&read, &json!({})).is_empty());
        let weak = json!({"templates": [
            row("Line", 40, &[("infantry", 9)], 18.0, 360.0, 90.0),
            row("Austrian", 7, &[("infantry", 6)], 12.0, 200.0, 50.0),
        ]});
        let v = weak_templates(&weak, &json!({}));
        assert_eq!(v.len(), 1);
        assert_eq!(
            (v[0].action.clone(), v[0].reference.as_str()),
            (Action::Convert, "Line")
        );
    }

    #[test]
    fn a_template_the_plan_upgrades_itself_is_left_to_that_entry() {
        let mut p = plan();
        p["templates"] = json!([{"base": "Sicherungs-Division", "name": "Infanterie-Division"}]);
        assert!(weak_templates(&germany(), &p)
            .iter()
            .all(|v| v.template != "Sicherungs-Division"));
    }

    #[test]
    fn the_layout_sent_is_the_reference_columns_and_support() {
        let r = row("Line", 1, &[("infantry", 4)], 8.0, 1.0, 1.0);
        let (cols, support) = layout(&r);
        assert_eq!(
            cols,
            vec![
                vec!["infantry".to_string(); 3],
                vec!["infantry".to_string()]
            ]
        );
        assert_eq!(support, vec!["engineer", "artillery"]);
    }

    /// (template, defence, soft attack, hard attack, record) as hoi4_sim answered.
    type SimRow = (&'static str, f64, f64, f64, &'static str);
    /// (template, divisions, composition, width, estimate: defence, soft, hard)
    type Recorded<'a> = (&'a str, u64, &'a [(&'a str, u64)], f64, [f64; 3]);

    /// t1939h (1.20.0, 1939 bookmark, 9 Nov runs): the recorded hoi4_template_get rows with their
    /// equipment_stats_estimate, and what hoi4_sim op=division answers for the same rows on the
    /// 1.20.0 files (sim::tests::recorded_template_get_rows_match_exactly printed these; width,
    /// HP, manpower and need matched the rows exactly). The estimate summed each battalion's
    /// main equipment fully and gave the Panzer-Division 87 soft and 116.7 hard attack; the exact
    /// numbers are 32.4 and 6.2. With the estimate the motorised and cavalry formations were
    /// measured against the Panzer-Division; with the exact numbers the Infanterie-Division is the
    /// best reference per width, and the estimate no longer changes any verdict.
    fn t1939h() -> (Value, Vec<SimRow>) {
        // template, divisions, composition, width, estimate (defence, soft, hard)
        let rows: [Recorded; 9] = [
            (
                "Infanterie-Division",
                83,
                &[("infantry", 9)],
                18.0,
                [291.0, 116.0, 17.0],
            ),
            (
                "Gebirgs-Division",
                3,
                &[("mountaineers", 9)],
                18.0,
                [280.0, 90.0, 15.0],
            ),
            (
                "Fallschirmjäger-Division",
                1,
                &[("paratrooper", 5)],
                10.0,
                [140.0, 45.0, 7.5],
            ),
            (
                "Infanterie-Division (mot.)",
                4,
                &[("motorized", 9)],
                18.0,
                [319.0, 125.0, 18.5],
            ),
            (
                "Leichte Division",
                4,
                &[("light_armor", 1), ("motorized", 4)],
                10.0,
                [172.8, 64.5, 36.3],
            ),
            (
                "Panzer-Division",
                7,
                &[("light_armor", 4), ("motorized", 3)],
                14.0,
                [159.2, 87.0, 116.7],
            ),
            (
                "SS-Regiment",
                3,
                &[("motorized", 3)],
                6.0,
                [95.0, 53.0, 6.5],
            ),
            (
                "Kavallerie-Brigade",
                1,
                &[("cavalry", 3)],
                6.0,
                [112.0, 36.0, 6.0],
            ),
            (
                "Sicherungs-Division",
                16,
                &[("infantry", 9)],
                18.0,
                [252.0, 81.0, 13.5],
            ),
        ];
        let templates: Vec<Value> = rows
            .iter()
            .map(|(n, d, comp, w, e)| {
                let mut r = row(n, *d, comp, *w, 0.0, 0.0);
                r.as_object_mut().unwrap().remove("division_stats");
                r.as_object_mut().unwrap().remove("division_record");
                r["equipment_stats_estimate"] =
                    json!({"defense": e[0], "soft_attack": e[1], "hard_attack": e[2]});
                r
            })
            .collect();
        // hoi4_sim op=division: defence, soft, hard attack, record
        let sim = vec![
            ("Infanterie-Division", 288.3, 98.5, 16.0, "d-85d20c5df9d5"),
            ("Gebirgs-Division", 282.8, 85.5, 15.0, "d-87f664e86610"),
            (
                "Fallschirmjäger-Division",
                140.0,
                45.0,
                7.5,
                "d-e294aeb2a70e",
            ),
            (
                "Infanterie-Division (mot.)",
                313.8,
                99.4,
                16.1,
                "d-33be5fb20cbb",
            ),
            ("Leichte Division", 168.3, 41.4, 7.7, "d-190871ddb689"),
            ("Panzer-Division", 140.3, 32.4, 6.2, "d-f381e4d5a60e"),
            ("SS-Regiment", 89.5, 40.0, 5.5, "d-a50d4086981c"),
            ("Kavallerie-Brigade", 98.0, 27.9, 4.7, "d-8dff37996ee1"),
            ("Sicherungs-Division", 252.0, 81.0, 13.5, "d-4355041b00cc"),
        ];
        (json!({"templates": templates}), sim)
    }

    struct Sim(Vec<SimRow>);
    impl Tools for Sim {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            assert_eq!(name, "hoi4_sim");
            assert_eq!(args["op"], json!("division"));
            let t = text(&args["template"]["template"]);
            let (_, d, s, h, rec) = self.0.iter().find(|x| x.0 == t).copied().unwrap();
            Ok(json!({"stats": {"defense": d, "soft_attack": s, "hard_attack": h}, "record": rec}))
        }
    }

    #[test]
    fn the_t1939h_decision_is_made_from_exact_statistics_and_the_estimate_is_gone() {
        let (read, sim) = t1939h();
        let plan = json!({"training": [{"template": "Panzer-Division"}, {"template": "Infanterie-Division"},
            {"template": "Gebirgs-Division"}],
            "templates": [{"name": "Infanterie-Division"}, {"name": "Sicherungs-Panzer-Abteilung"},
                {"name": "Gebirgs-Division"}, {"name": "Sicherungs-Division"}, {"name": "Panzer-Division"}],
            "formations": {"act": true, "keep": ["Sicherungs-Panzer-Abteilung"]}});
        // without exact statistics only the width rule judges (the estimate is not read)
        let bare = weak_templates(&read, &plan);
        assert!(bare
            .iter()
            .all(|v| v.why.starts_with("small") && !v.why.contains("per width")));
        let (exact, faults) = with_exact_stats(&Sim(sim.clone()), &read);
        assert!(faults.is_empty());
        let v = weak_templates(&exact, &plan);
        let by = |n: &str| v.iter().find(|x| x.template == n).cloned().unwrap();
        // the paratroopers: less defence and attack per width than the infantry, from the sim
        let fj = by("Fallschirmjäger-Division");
        assert_eq!(
            (fj.action.clone(), fj.reference.as_str()),
            (Action::Disband, "Infanterie-Division")
        );
        assert!(
            fj.why
                .contains("exact, hoi4_sim d-e294aeb2a70e against d-85d20c5df9d5"),
            "{}",
            fj.why
        );
        assert!(
            fj.why
                .contains("defence 14.0 and attack 5.2 per width against 16.0 and 6.4"),
            "{}",
            fj.why
        );
        // the estimate put the Panzer-Division's attack at 203.7 (14.5 per width) and made it the
        // reference of the motorised and cavalry formations; the exact 38.6 does not
        for n in ["SS-Regiment", "Kavallerie-Brigade"] {
            assert_eq!(by(n).reference, "Infanterie-Division", "{n}");
        }
        // the estimate changes nothing any more
        let mut wild = exact.clone();
        for r in wild["templates"].as_array_mut().unwrap() {
            r["equipment_stats_estimate"] =
                json!({"defense": 1.0, "soft_attack": 999.0, "hard_attack": 999.0});
        }
        assert_eq!(weak_templates(&wild, &plan), v);
        // kept: the motorised infantry and the light division use their width as well
        assert!(v.iter().all(
            |x| x.template != "Infanterie-Division (mot.)" && x.template != "Leichte Division"
        ));
    }

    /// The versus detail hoi4_sim gives (sim::tests::a_tank_division_seen_in_our_battle_...):
    /// the main template under full damage names its fixes; a tank template pierced loses its
    /// armour; a template at full both ways gives no row.
    #[test]
    fn the_armour_gap_names_the_main_template_and_pierced_tanks() {
        let v = |ot: f64, tt: f64, armor: f64| {
            json!({"our_tier": ot, "their_tier": tt, "full": 1.0, "our_piercing": 8.4,
            "our_armor": armor, "enemy_armor": 42.0, "enemy_armor_from": "FRA/Division Cuirassee (battle 4411, 1940-05-14)",
            "enemy_piercing": 30.0, "enemy_piercing_from": "FRA/Division Cuirassee (battle 4411, 1940-05-14)",
            "fixes": [{"change": "add support company anti_tank", "piercing": 43.6, "tier": 1.0, "ic_added": 30.0}]})
        };
        let rows = gap_rows(
            Some("Infanterie-Division"),
            &[
                (
                    "Infanterie-Division".into(),
                    84,
                    v(0.5, 1.0, 0.0),
                    json!("d-1"),
                ),
                ("Panzer-Division".into(), 6, v(1.0, 1.0, 16.0), json!("d-2")),
                (
                    "Leichte Division".into(),
                    3,
                    v(0.5, 0.5, 40.0),
                    json!("d-3"),
                ),
            ],
        );
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows[0].starts_with("Infanterie-Division (84 divisions): piercing 8.4 against armour 42.0 of FRA/Division Cuirassee"));
        assert!(rows[0].contains("cheapest fixes: add support company anti_tank (piercing 43.6, tier 1.0, IC +30.0 per division)"));
        assert!(
            rows[1].starts_with("Panzer-Division (6 divisions): armour 16.0 is pierced by 30.0")
        );
        // nothing below full: no row
        assert!(gap_rows(Some("A"), &[("A".into(), 9, v(1.0, 0.5, 0.0), json!("d"))]).is_empty());
    }
}
