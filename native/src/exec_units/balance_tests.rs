//! The force balance on recorded hours (fixtures/force_balance.json: the runs' own hoi4_armies and
//! hoi4_wars bodies at the Polish preparation, war days in Poland, the western preparation and the
//! days before France broke in; each with the allocation row of that hour, whose per-stretch charged
//! enemy is fed back as the enemy reader's estimate). Each hour is allocated twice, the enemy
//! unconserved (as recorded) and conserved, and the chain's properties are asserted on the second.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

use super::alloc::{allocate, front_tasks, AllocParams, Allocation, Task};
use super::core_draft::Picture;
use super::front::{FrontModel, FrontParams, Relation};
use super::odds::GroundRules;
use super::world::{TemplateBook, World};

macro_rules! chk {
    ($f:ident, $c:expr, $($m:tt)*) => {
        if !$c {
            let msg = format!($($m)*);
            eprintln!("[balance RED] {msg}");
            $f.push(msg);
        }
    };
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/force_balance.json")).unwrap()
}

fn picture(m: &Value, enemy_scale: f64) -> Picture {
    let segs: Vec<Value> = m["enemy"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, e)| {
            let e = e.as_f64().unwrap_or(0.0) * enemy_scale;
            json!({"key": k, "expected": e, "worst": e, "horizon_h": 168})
        })
        .collect();
    Picture::from_bodies(
        1,
        &[("clock", json!({"player": m["player"]})), ("armies", m["armies"].clone()), ("wars", m["wars"].clone())],
        &[("enemy_estimate", json!({}), json!({"segments": segs}))],
    )
}

fn run(m: &Value, conserve: bool, enemy_scale: f64, prev: Option<&Allocation>) -> (World, FrontModel, Allocation) {
    let p = picture(m, enemy_scale);
    let w = World::from_picture(&p, &TemplateBook::default(), &json!({}));
    let fp = FrontParams { conserve, ..FrontParams::default() };
    let model = FrontModel::build(&w, &TemplateBook::default(), &fp, &GroundRules::vanilla());
    let focus: BTreeSet<String> = m["focus"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    let at_war: BTreeSet<String> = model.segments.iter().filter(|s| s.relation == Relation::War).map(|s| s.tag.clone()).collect();
    let war_due: BTreeSet<String> = m["war_due_tags"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).filter(|t| !at_war.contains(t)).collect();
    let ap = AllocParams { focus, war_due, front: front_tasks(&w, &BTreeMap::new()), ..AllocParams::default() };
    let a = allocate(&w, &model, &fp, &GroundRules::vanilla(), &ap, &BTreeMap::new(), prev, 1 + prev.map_or(0, |p| p.made_at));
    (w, model, a)
}

/// (charged enemy over the focus, seen there, hold need of every border at war or due, attack
/// quota, attackers incl. front divisions above their hold, shape, armour axis)
fn figures(model: &FrontModel, a: &Allocation) -> (f64, f64, usize, usize, u64, String) {
    let f: Vec<&super::front::Segment> = model.segments.iter().filter(|s| a.focus.contains(&s.tag)).collect();
    let charged: f64 = f.iter().filter_map(|s| s.enemy).sum();
    let seen: f64 = f.iter().filter_map(|s| s.enemy_seen).sum();
    let need: usize = model.segments.iter().filter(|s| s.relation != Relation::Peace || a.war_due_tags.contains(&s.tag)).map(|s| s.need).sum();
    let attack: usize = a.quota.values().map(|q| q.1).sum();
    let attackers: u64 = a.stretches.iter().filter_map(|s| s["attackers"].as_u64()).sum();
    let shape = a.decisions.iter().filter(|d| d["kind"] == "operation_shape").map(|d| format!("{}:{}", d["tag"].as_str().unwrap_or(""), d["shape"].as_str().unwrap_or(""))).collect::<Vec<_>>().join(",");
    (charged, seen, need, attack, attackers, shape)
}

#[test]
fn the_recorded_hours_hold_what_they_must_and_fund_the_main_effort() {
    let f = fixture();
    let mut table = Vec::new();
    let mut fails: Vec<String> = Vec::new();
    for (name, m) in f["moments"].as_object().unwrap() {
        let (_, m0, a0) = run(m, false, 1.0, None);
        let (w, model, a) = run(m, true, 1.0, None);
        let owned = w.divs.len();
        let (c0, _, n0, k0, x0, s0) = figures(&m0, &a0);
        let (c1, seen, n1, k1, x1, s1) = figures(&model, &a);
        let row = format!("{name}: divs {owned} seen {seen:.0} | charged {c0:.0}->{c1:.0} need {n0}->{n1} attack {k0}->{k1} attackers {x0}->{x1} shape {s0}->{s1} armour {:?} reserve {} free {} front {} covered {:?}",
            a.armour_axis, model.reserve_answer, a.free, a.front.len(), a.covered);
        eprintln!("[balance] {row}");
        for s in model.segments.iter().filter(|s| s.relation != Relation::Peace || a.war_due_tags.contains(&s.tag)) {
            eprintln!("[seg] {name} {} {:?} front {} seen {:?} charged {:?} worst {:?} need {} odds {} own {} quota {:?}", s.key, s.relation, s.frontage, s.enemy_seen, s.enemy, s.enemy_worst, s.need, s.need_by_odds, s.own.len(), a.quota.get(&s.key));
        }
        table.push(row);
        // the enemy is counted once: per enemy, the charges sum to what is seen plus its free mass
        let mut per: BTreeMap<&str, (f64, f64, f64)> = BTreeMap::new();
        for s in &model.segments {
            let e = per.entry(s.tag.as_str()).or_default();
            e.0 += s.enemy.unwrap_or(0.0);
            e.1 += s.enemy_seen.unwrap_or(0.0);
            e.2 = e.2.max(s.enemy_worst.unwrap_or(0.0) - s.enemy_seen.unwrap_or(0.0));
        }
        for (t, (c, s, u)) in &per {
            chk!(fails, *c <= s + u + 1.0 + 1e-6, "{name}: {t} charged {c:.1} over seen {s:.1} + free mass {u:.1}");
        }
        // the holds of the borders nobody attacks fit the army we have (a border we attack is held
        // by its attackers)
        let quiet: usize = model.segments.iter().filter(|s| (s.relation != Relation::Peace || a.war_due_tags.contains(&s.tag)) && a.quota.get(&s.key).is_none_or(|q| q.1 == 0)).map(|s| s.need).sum();
        chk!(fails, quiet <= owned, "{name}: hold need {quiet} of the borders not attacked over {owned} divisions");
        // no border at war or due is left below its hold while divisions go to attacks
        if k1 > 0 {
            chk!(fails, a.hold_shortfall == 0, "{name}: an attack is funded while a hold is short");
        }
        // at war with the focus enemy and outnumbering it there, the main effort is funded
        let focus_war = model.segments.iter().any(|s| a.focus.contains(&s.tag) && s.relation == Relation::War);
        if focus_war && owned as f64 > 2.0 * c1 {
            chk!(fails, x1 > 0, "{name}: at war with {owned} against {c1:.0} charged and no attacker");
        }
        // armour goes to the main axis
        if k1 > 0 && w.divs.iter().any(|d| d.fast) {
            let axis = a.armour_axis.clone().unwrap_or_default();
            let fast_on = a.task.iter().filter(|(d, t)| w.divs[w.div_index[*d]].fast && **t == Task::Attack(axis.clone())).count();
            let fast_elsewhere = a.task.iter().filter(|(d, t)| w.divs[w.div_index[*d]].fast && matches!(t, Task::Attack(s) if *s != axis)).count();
            chk!(fails, fast_on >= fast_elsewhere, "{name}: {fast_on} fast on the axis {axis}, {fast_elsewhere} elsewhere");
        }
        // nothing material changed: the re-run moves nothing
        let (_, _, again) = run(m, true, 1.0, Some(&a));
        chk!(fails, again.moved <= owned / 20, "{name}: a re-run on the same hour moved {} divisions", again.moved);
    }
    // the war hours must show what the replaced balance never did: a funded attack
    assert!(table.iter().any(|r| !r.contains("attackers 0->0") || r.contains("attack 0->0") && !r.contains("->0 shape")), "{table:#?}");
    assert!(fails.is_empty(), "{fails:#?}");
}

#[test]
fn a_truly_superior_enemy_still_makes_it_hold() {
    let f = fixture();
    let m = &f["moments"]["bed677:1939.09.06"];
    // the same hour with an enemy five times what was charged and seen
    let mut big = m.clone();
    let wars = serde_json::to_string(&big["wars"]).unwrap();
    big["wars"] = serde_json::from_str(&wars).unwrap();
    let (_, model, a) = run(&big, true, 5.0, None);
    let (c, _, need, attack, _, shape) = figures(&model, &a);
    eprintln!("[balance superior] charged {c:.0} need {need} attack {attack} shape {shape} {:?} {}", a.quota, serde_json::to_string(&a.decisions.iter().filter(|d| d["kind"] == "operation_shape").collect::<Vec<_>>()).unwrap());
    let (_, model1, a1) = run(m, true, 1.0, None);
    let (_, _, need1, _, _, _) = figures(&model1, &a1);
    // the extra attackers the shape funds beyond the stretches' own holders
    let extra = |a: &Allocation| -> u64 { a.decisions.iter().filter(|d| d["kind"] == "operation_shape").flat_map(|d| d["attack"].as_array().cloned().unwrap_or_default()).filter_map(|x| x[2].as_u64()).sum() };
    assert!(need >= need1, "a stronger enemy never lowers the hold: {need} < {need1}");
    assert!(extra(&a) <= extra(&a1), "a stronger enemy never raises the attack: {} > {}", extra(&a), extra(&a1));
    let _ = attack;
}

#[test]
fn nothing_in_the_balance_is_country_specific() {
    // the recorded Polish war hour with every tag renamed: the same quotas under other names
    let f = fixture();
    let m = &f["moments"]["bed677:1939.09.06"];
    let text = serde_json::to_string(m).unwrap();
    let renamed = text.replace("\"GER\"", "\"XGR\"").replace(":GER\"", ":XGR\"").replace("\"POL\"", "\"XPL\"").replace(":POL\"", ":XPL\"").replace("\"FRA\"", "\"XFR\"").replace(":FRA\"", ":XFR\"");
    let r: Value = serde_json::from_str(&renamed).unwrap();
    let (_, _, a) = run(m, true, 1.0, None);
    let (_, _, b) = run(&r, true, 1.0, None);
    let q = |a: &Allocation| a.quota.iter().map(|(k, q)| (k.replace("POL", "XPL").replace("FRA", "XFR").replace("GER", "XGR"), *q)).collect::<BTreeMap<_, _>>();
    assert_eq!(q(&a), q(&b));
}
