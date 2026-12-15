//! Mobile divisions: classed by their real statistics, never by a name.
//!
//! Each fielded own template is read once (and again a week later, an edit changes it) through
//! `hoi4_sim op=division` (exact width, speed, hardness, breakthrough, attacks and defence from the
//! loaded files with our held equipment, technologies and doctrines). The LINE template is the one
//! most divisions use; a template is MOBILE when it marches clearly faster than the line
//! (`units.mobile.speed_ratio`), or is hard (armour: `units.mobile.hardness_min`), or breaks
//! through far more per width (`units.mobile.breakthrough_ratio`). The lane's template book then
//! carries `fast` (the allocator puts fast divisions on the axis of main effort, the operation's
//! Close phase arms the pocket with them), real width and speed, and attack/defence relative to
//! the line division (the Fighter class the odds use; `units.mobile.stat_classes: false` keeps
//! them at 1).
//!
//! Rows (once a game day): `mobile` (the mobile divisions ready to lead, the spent ones to pull
//! out and refit, each with its numbers) and `force_demand` (per family the mobile divisions the
//! owned operations want and the ones held, by when) for the production side.
use super::core_draft::{GameHour, Picture, DAY};
use super::world::{TemplateBook, TemplateFacts, World};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Plan key `units.mobile` (all optional).
#[derive(Clone, Debug, PartialEq)]
pub struct MobileParams {
    /// a template marching at least this many times the line's speed is mobile
    pub speed_ratio: f64,
    /// a template at least this hard is armour (mobile however fast)
    pub hardness_min: f64,
    /// a template breaking through at least this many times the line per width is mobile
    pub breakthrough_ratio: f64,
    /// organisation share below which a mobile division is spent (pulled out to recover)
    pub spent_org: f64,
    /// organisation and strength share a mobile division needs to lead an attack
    pub ready_share: f64,
    /// the share of all divisions an owned operation wants mobile (the force demand)
    pub share_wanted: f64,
    /// game days the demand is wanted by when no operation names a start
    pub demand_days: i64,
    /// attack/defence classes from the statistics (false: 1 for every template)
    pub stat_classes: bool,
    /// game days before a template's statistics are read again
    pub reread_days: i64,
    /// templates read through the sim in one hour at most
    pub reads_per_hour: usize,
}

impl Default for MobileParams {
    fn default() -> Self {
        MobileParams {
            speed_ratio: 1.5,
            hardness_min: 0.5,
            breakthrough_ratio: 2.0,
            spent_org: 0.35,
            ready_share: 0.7,
            share_wanted: 0.2,
            demand_days: 90,
            stat_classes: true,
            reread_days: 7,
            reads_per_hour: 2,
        }
    }
}

impl MobileParams {
    pub fn from_plan(plan: &Value) -> MobileParams {
        let m = &plan["units"]["mobile"];
        let d = MobileParams::default();
        let f = |k: &str, v: f64| m[k].as_f64().filter(|x| *x >= 0.0).unwrap_or(v);
        MobileParams {
            speed_ratio: f("speed_ratio", d.speed_ratio),
            hardness_min: f("hardness_min", d.hardness_min),
            breakthrough_ratio: f("breakthrough_ratio", d.breakthrough_ratio),
            spent_org: f("spent_org", d.spent_org),
            ready_share: f("ready_share", d.ready_share),
            share_wanted: f("share_wanted", d.share_wanted),
            demand_days: m["demand_days"].as_i64().unwrap_or(d.demand_days),
            stat_classes: m["stat_classes"].as_bool().unwrap_or(d.stat_classes),
            reread_days: m["reread_days"].as_i64().unwrap_or(d.reread_days),
            reads_per_hour: m["reads_per_hour"]
                .as_u64()
                .map_or(d.reads_per_hour, |v| v as usize),
        }
    }
}

/// Template name -> fielded divisions, from the picture's division rows.
fn fielded(pic: &Picture) -> BTreeMap<String, usize> {
    let mut n = BTreeMap::new();
    let rows = pic
        .body("divisions")
        .and_then(|b| b["divisions"].as_array().cloned())
        .or_else(|| {
            pic.extra_of("hoi4_army_state")
                .next()
                .and_then(|b| b["divisions"].as_array().cloned())
        })
        .unwrap_or_default();
    for r in rows {
        if let Some(t) = r["template"].as_str() {
            *n.entry(t.to_string()).or_default() += 1;
        }
    }
    n
}

fn sim_args(template: &str) -> Value {
    json!({"op": "division", "template": template, "detail": true, "record": false})
}

/// The sim reads this hour: fielded templates never read or read `reread_days` ago, most
/// divisions first, at most `reads_per_hour`.
pub fn extra_reads(book: &TemplateBook, pic: &Picture) -> Vec<(String, Value)> {
    let p = MobileParams::default();
    let mut due: Vec<(usize, String)> = fielded(pic)
        .into_iter()
        .filter(|(t, _)| {
            book.real
                .get(t)
                .is_none_or(|(h, _)| pic.hour - h >= p.reread_days * DAY)
        })
        .map(|(t, n)| (n, t))
        .collect();
    due.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    due.into_iter()
        .take(p.reads_per_hour)
        .map(|(_, t)| ("hoi4_sim".to_string(), sim_args(&t)))
        .collect()
}

/// The statistics of one template as the sim gives them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub width: f64,
    pub speed: f64,
    pub hardness: f64,
    pub breakthrough: f64,
    pub soft_attack: f64,
    pub hard_attack: f64,
    pub defense: f64,
}

impl Stats {
    pub fn of(v: &Value) -> Option<Stats> {
        let f = |k: &str| v[k].as_f64().filter(|x| x.is_finite());
        Some(Stats {
            width: f("width").filter(|w| *w > 0.0)?,
            speed: f("speed").unwrap_or(0.0),
            hardness: f("hardness").unwrap_or(0.0),
            breakthrough: f("breakthrough").unwrap_or(0.0),
            soft_attack: f("soft_attack").unwrap_or(0.0),
            hard_attack: f("hard_attack").unwrap_or(0.0),
            defense: f("defense").unwrap_or(0.0),
        })
    }
}

/// Whether a template is mobile against the line template, and why.
pub fn classify(t: &Stats, line: &Stats, p: &MobileParams) -> (bool, String) {
    if line.speed > 0.0 && t.speed >= p.speed_ratio * line.speed {
        return (
            true,
            format!(
                "speed {:.1} >= {} x line {:.1}",
                t.speed, p.speed_ratio, line.speed
            ),
        );
    }
    if t.hardness >= p.hardness_min {
        return (
            true,
            format!("hardness {:.2} >= {}", t.hardness, p.hardness_min),
        );
    }
    let per_w = |s: &Stats| s.breakthrough / s.width.max(1.0);
    if per_w(line) > 0.0 && per_w(t) >= p.breakthrough_ratio * per_w(line) {
        return (
            true,
            format!(
                "breakthrough/width {:.2} >= {} x line {:.2}",
                per_w(t),
                p.breakthrough_ratio,
                per_w(line)
            ),
        );
    }
    (
        false,
        format!(
            "speed {:.1}, hardness {:.2}, breakthrough/width {:.2}: line-like",
            t.speed,
            t.hardness,
            per_w(t)
        ),
    )
}

/// Take this hour's sim answers into the book and class every template read against the line.
pub fn absorb(book: &mut TemplateBook, pic: &Picture, plan: &Value) {
    let mut changed = false;
    for (k, v) in pic.extra.iter().filter(|(k, _)| k.starts_with("hoi4_sim ")) {
        let Some(name) = serde_json::from_str::<Value>(&k["hoi4_sim ".len()..])
            .ok()
            .and_then(|a| a["template"].as_str().map(str::to_string))
        else {
            continue;
        };
        let stats = if v["stats"].is_object() {
            v["stats"].clone()
        } else {
            Value::Null
        };
        // an answer without statistics is kept too (not asked again before the re-read)
        book.real.insert(name, (pic.hour, stats));
        changed = true;
    }
    if !changed {
        return;
    }
    let p = MobileParams::from_plan(plan);
    let counts = fielded(pic);
    let stats: BTreeMap<&String, Stats> = book
        .real
        .iter()
        .filter_map(|(n, (_, v))| Some((n, Stats::of(v)?)))
        .collect();
    let Some(line) = stats
        .iter()
        .max_by(|a, b| {
            let n = |x: &String| counts.get(x).copied().unwrap_or(0);
            n(a.0).cmp(&n(b.0)).then(b.0.cmp(a.0))
        })
        .map(|(_, s)| *s)
    else {
        return;
    };
    let plan_rows = TemplateBook::from_plan(plan);
    for (name, s) in &stats {
        // a plan row about the template wins (the strategist's own model)
        if plan_rows.by_name.contains_key(*name) {
            continue;
        }
        let (fast, _) = classify(s, &line, &p);
        let rel = |a: f64, b: f64| {
            if p.stat_classes && b > 0.0 {
                a / b
            } else {
                1.0
            }
        };
        book.by_name.insert(
            (*name).clone(),
            TemplateFacts {
                fast,
                attack: rel(
                    s.soft_attack + s.hard_attack,
                    line.soft_attack + line.hard_attack,
                ),
                defence: rel(s.defense, line.defense),
                breakthrough: rel(s.breakthrough, line.breakthrough),
                width: s.width,
                paratroopers: false,
                marines: false,
                speed: (s.speed > 0.0).then_some(s.speed),
                hardness: Some(s.hardness),
            },
        );
    }
}

/// The mobile divisions among `divs` (indices into `w.divs`) ready to lead an attack, best first
/// (organisation x strength, then breakthrough of their template). Seat of the pocket closing and
/// the breakthrough: `mobile_divisions(w, book, &group_divs)`.
pub fn mobile_divisions(w: &World, book: &TemplateBook, divs: &[usize]) -> Vec<usize> {
    let p = MobileParams::default();
    mobile_with(w, book, divs, &p)
}

pub fn mobile_with(w: &World, book: &TemplateBook, divs: &[usize], p: &MobileParams) -> Vec<usize> {
    let mut out: Vec<(f64, f64, usize)> = divs
        .iter()
        .copied()
        .filter(|&i| i < w.divs.len())
        .filter(|&i| w.divs[i].fast)
        .filter(|&i| w.divs[i].org.min(w.divs[i].strength) >= p.ready_share)
        .map(|i| {
            let d = &w.divs[i];
            (
                d.org * d.strength,
                book.facts(d.template.as_deref()).breakthrough,
                i,
            )
        })
        .collect();
    out.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then(b.1.total_cmp(&a.1))
            .then(a.2.cmp(&b.2))
    });
    out.into_iter().map(|x| x.2).collect()
}

/// The mobile divisions among `divs` whose organisation is spent: to be pulled out of the line to
/// recover (lowest organisation first).
pub fn spent_mobile(w: &World, divs: &[usize], p: &MobileParams) -> Vec<usize> {
    let mut out: Vec<usize> = divs
        .iter()
        .copied()
        .filter(|&i| i < w.divs.len() && w.divs[i].fast && w.divs[i].org < p.spent_org)
        .collect();
    out.sort_by(|a, b| w.divs[*a].org.total_cmp(&w.divs[*b].org).then(a.cmp(b)));
    out
}

/// A template's family for the production side, by its statistics.
pub fn family(f: &TemplateFacts, p: &MobileParams) -> &'static str {
    if f.hardness.is_some_and(|h| h >= p.hardness_min) {
        "armour"
    } else if f.fast {
        "motorised"
    } else {
        "line"
    }
}

/// `force_demand` rows: per mobile family, the divisions the owned operations want
/// (`share_wanted` of all divisions, split by the families' present shares, armour first when
/// none is held) against those held, by `by_hour`. Fields: kind, family, want, have, short,
/// by_hour, template (the fielded template of the family with the most divisions: the one to
/// train), why.
pub fn force_demand(
    w: &World,
    book: &TemplateBook,
    p: &MobileParams,
    operations: usize,
    by_hour: GameHour,
) -> Vec<Value> {
    if operations == 0 || w.divs.is_empty() {
        return Vec::new();
    }
    let mut have: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut top: BTreeMap<&'static str, BTreeMap<&str, usize>> = BTreeMap::new();
    for d in &w.divs {
        let fam = family(&book.facts(d.template.as_deref()), p);
        *have.entry(fam).or_default() += 1;
        if let Some(t) = d.template.as_deref() {
            *top.entry(fam).or_default().entry(t).or_default() += 1;
        }
    }
    let total = w.divs.len() as f64;
    let want_all = (p.share_wanted * total).ceil() as usize;
    let (arm, mot) = (
        have.get("armour").copied().unwrap_or(0),
        have.get("motorised").copied().unwrap_or(0),
    );
    let armour_share = if arm + mot == 0 {
        0.5
    } else {
        arm as f64 / (arm + mot) as f64
    };
    let want_arm = (want_all as f64 * armour_share).round() as usize;
    let mut out = Vec::new();
    for (fam, want, held) in [
        ("armour", want_arm, arm),
        ("motorised", want_all.saturating_sub(want_arm), mot),
    ] {
        let template = top.get(fam).and_then(|m| {
            m.iter()
                .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
                .map(|(t, _)| t.to_string())
        });
        out.push(json!({"kind": "force_demand", "family": fam, "want": want, "have": held,
            "short": want.saturating_sub(held), "by_hour": by_hour, "template": template,
            "why": format!("{operations} owned operation(s) want {:.0}% of {} divisions mobile (units.mobile.share_wanted)", p.share_wanted * 100.0, w.divs.len())}));
    }
    out
}

/// The daily rows: `mobile` and `force_demand`. `operations`: the owned operations with an axis;
/// `start`: the earliest planned start among them, when known.
pub fn rows(
    w: &World,
    book: &mut TemplateBook,
    plan: &Value,
    operations: usize,
    start: Option<GameHour>,
) -> Vec<Value> {
    if book.mobile_row_hour.is_some_and(|h| w.hour - h < DAY) {
        return Vec::new();
    }
    book.mobile_row_hour = Some(w.hour);
    let p = MobileParams::from_plan(plan);
    let all: Vec<usize> = (0..w.divs.len()).collect();
    let ready = mobile_with(w, book, &all, &p);
    let spent = spent_mobile(w, &all, &p);
    let fast = w.divs.iter().filter(|d| d.fast).count();
    let classes: BTreeMap<&String, Value> = book
        .real
        .iter()
        .filter_map(|(n, _)| {
            let f = book.by_name.get(n)?;
            Some((n, json!({"mobile": f.fast, "family": family(f, &p), "speed": f.speed, "hardness": f.hardness,
                "width": f.width, "attack": (f.attack * 100.0).round() / 100.0, "breakthrough": (f.breakthrough * 100.0).round() / 100.0})))
        })
        .collect();
    let id = |v: &[usize]| {
        v.iter().take(40).map(|&i| json!({"id": w.divs[i].id, "org": (w.divs[i].org * 100.0).round() / 100.0, "army": w.divs[i].army})).collect::<Vec<_>>()
    };
    let mut out = vec![
        json!({"kind": "mobile", "hour": w.hour, "mobile": fast, "ready": ready.len(), "spent": spent.len(),
        "ready_divisions": id(&ready), "spent_divisions": id(&spent), "templates": classes,
        "chosen": if spent.is_empty() { "lead with the ready mobile divisions" } else { "pull the spent mobile divisions out to recover" },
        "rule": format!("mobile by statistics against the line template (speed x{}, hardness {}, breakthrough/width x{}); spent below {} organisation",
            p.speed_ratio, p.hardness_min, p.breakthrough_ratio, p.spent_org)}),
    ];
    out.extend(force_demand(
        w,
        book,
        &p,
        operations,
        start.unwrap_or(w.hour + p.demand_days * DAY),
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::world::Div;

    fn st(speed: f64, hardness: f64, bt: f64, width: f64) -> Stats {
        Stats {
            width,
            speed,
            hardness,
            breakthrough: bt,
            soft_attack: 10.0,
            hard_attack: 1.0,
            defense: 20.0,
        }
    }

    #[test]
    fn classes_by_statistics_not_names() {
        let p = MobileParams::default();
        let line = st(4.0, 0.1, 8.0, 18.0);
        assert!(
            classify(&st(12.0, 0.1, 8.0, 18.0), &line, &p).0,
            "motorised: speed"
        );
        assert!(
            classify(&st(4.0, 0.8, 40.0, 30.0), &line, &p).0,
            "slow heavy armour: hardness"
        );
        assert!(
            !classify(&st(4.0, 0.1, 9.0, 18.0), &line, &p).0,
            "another infantry"
        );
    }

    fn world(rows: &[(&str, bool, f64)]) -> World {
        let mut w = World::default();
        for (i, (t, fast, org)) in rows.iter().enumerate() {
            w.divs.push(Div {
                id: format!("d{i}"),
                template: Some(t.to_string()),
                fast: *fast,
                org: *org,
                strength: 1.0,
                ..Default::default()
            });
        }
        w
    }

    #[test]
    fn ready_first_spent_out() {
        let w = world(&[
            ("inf", false, 1.0),
            ("pz", true, 0.9),
            ("pz", true, 0.2),
            ("pz", true, 1.0),
        ]);
        let b = TemplateBook::default();
        assert_eq!(mobile_divisions(&w, &b, &[0, 1, 2, 3]), vec![3, 1]);
        assert_eq!(
            spent_mobile(&w, &[0, 1, 2, 3], &MobileParams::default()),
            vec![2]
        );
    }

    #[test]
    fn demand_counts_what_operations_want() {
        let mut rows = vec![("inf", false, 1.0); 18];
        rows.push(("mot", true, 1.0));
        let w = world(&rows);
        let mut b = TemplateBook::default();
        b.by_name.insert(
            "mot".into(),
            TemplateFacts {
                fast: true,
                hardness: Some(0.2),
                width: 20.0,
                ..Default::default()
            },
        );
        let d = force_demand(&w, &b, &MobileParams::default(), 1, 500);
        let mot = d.iter().find(|r| r["family"] == "motorised").unwrap();
        assert_eq!(
            (
                mot["want"].clone(),
                mot["have"].clone(),
                mot["short"].clone()
            ),
            (json!(4), json!(1), json!(3))
        );
        assert!(force_demand(&w, &b, &MobileParams::default(), 0, 500).is_empty());
    }
}
