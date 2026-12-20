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
        let ok: bool = $c;
        if !ok {
            let msg = format!($($m)*);
            eprintln!("[balance RED] {msg}");
            $f.push(msg);
        }
    };
}

thread_local! {
    /// the side value the odds give our divisions over the foe's, when a test fixes it (None: the
    /// odds module's own); a recorded hour passes only at a neutral 1.0 too
    static FOE: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
}

fn gr() -> GroundRules {
    let r = GroundRules::vanilla();
    match FOE.with(|f| f.get()) {
        Some(v) => GroundRules { foe_value: v, ..r },
        None => r,
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/force_balance.json")).unwrap()
}

/// The enemy reader's estimate at that hour: the recorded charge is its worst case; its mean is the
/// recorded `enemy_expected` where the allocation row carries it, else rebuilt with the reader's
/// own formula (exec_enemy: no ledger read, the total is known x (1 + unseen_share) and each
/// segment gets seen plus unseen x reserve_reach / segments of that enemy), from what the hour's
/// reads show on each segment.
fn picture(m: &Value, enemy_scale: f64) -> Picture {
    let base = |segs: Vec<Value>| {
        Picture::from_bodies(
            1,
            &[
                ("clock", json!({"player": m["player"]})),
                ("armies", m["armies"].clone()),
                ("wars", m["wars"].clone()),
            ],
            &[("enemy_estimate", json!({}), json!({"segments": segs}))],
        )
    };
    // what the reads show per segment (no estimate fed)
    let w0 = World::from_picture(&base(vec![]), &TemplateBook::default(), &json!({}));
    let m0 = FrontModel::build(
        &w0,
        &TemplateBook::default(),
        &FrontParams {
            conserve: false,
            ..FrontParams::default()
        },
        &gr(),
    );
    let rp = crate::exec_enemy::Params::default();
    let mut known: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    for s in &m0.segments {
        let e = known.entry(s.tag.as_str()).or_default();
        e.0 += s.enemy_seen.unwrap_or(0.0);
        e.1 += 1.0;
    }
    let seen_of: BTreeMap<&str, (f64, &str)> = m0
        .segments
        .iter()
        .map(|s| {
            (
                s.key.as_str(),
                (s.enemy_seen.unwrap_or(0.0), s.tag.as_str()),
            )
        })
        .collect();
    let recorded = m["expected"].as_object();
    let segs: Vec<Value> = m["enemy"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, e)| {
            let worst = e.as_f64().unwrap_or(0.0) * enemy_scale;
            let mean = match recorded.and_then(|r| r.get(k)).and_then(Value::as_f64) {
                Some(x) => x * enemy_scale,
                None => match seen_of.get(k.as_str()) {
                    Some(&(seen, tag)) => {
                        let (kn, n) = known[tag];
                        (seen + kn * rp.unseen_share * rp.reserve_reach / n.max(1.0)) * enemy_scale
                    }
                    None => worst,
                },
            };
            json!({"key": k, "expected": mean.min(worst), "worst": worst, "horizon_h": 168})
        })
        .collect();
    base(segs)
}

fn run(
    m: &Value,
    conserve: bool,
    enemy_scale: f64,
    prev: Option<&Allocation>,
) -> (World, FrontModel, Allocation) {
    let p = picture(m, enemy_scale);
    let w = World::from_picture(&p, &TemplateBook::default(), &json!({}));
    let fp = FrontParams {
        conserve,
        ..FrontParams::default()
    };
    let model = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr());
    let focus: BTreeSet<String> = m["focus"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(String::from))
        .collect();
    let at_war: BTreeSet<String> = model
        .segments
        .iter()
        .filter(|s| s.relation == Relation::War)
        .map(|s| s.tag.clone())
        .collect();
    let war_due: BTreeSet<String> = m["war_due_tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(String::from))
        .filter(|t| !at_war.contains(t))
        .collect();
    let ap = AllocParams {
        focus,
        war_due,
        front: front_tasks(&w, &BTreeMap::new()),
        ..AllocParams::default()
    };
    let a = allocate(
        &w,
        &model,
        &fp,
        &gr(),
        &ap,
        &BTreeMap::new(),
        prev,
        1 + prev.map_or(0, |p| p.made_at),
    );
    (w, model, a)
}

/// Divisions per task kind: (attack, hold, reserve, front, op, none). `free` is the pool the
/// allocation may assign, not the divisions without a task.
fn task_counts(w: &World, a: &Allocation) -> (usize, usize, usize, usize, usize, usize) {
    let mut c = (0, 0, 0, 0, 0, 0);
    for d in &w.divs {
        match a.task.get(&d.id) {
            Some(Task::Attack(_)) => c.0 += 1,
            Some(Task::Hold(_)) => c.1 += 1,
            Some(Task::Reserve(_)) => c.2 += 1,
            Some(Task::Front(..)) => c.3 += 1,
            Some(Task::Op(..)) => c.4 += 1,
            None => c.5 += 1,
        }
    }
    c
}

/// (charged enemy over the focus, seen there, hold need of every border at war or due, attack
/// quota, attackers incl. front divisions above their hold, shape, armour axis)
fn figures(model: &FrontModel, a: &Allocation) -> (f64, f64, usize, usize, u64, String) {
    let f: Vec<&super::front::Segment> = model
        .segments
        .iter()
        .filter(|s| a.focus.contains(&s.tag))
        .collect();
    let charged: f64 = f.iter().filter_map(|s| s.enemy).sum();
    let seen: f64 = f.iter().filter_map(|s| s.enemy_seen).sum();
    let need: usize = model
        .segments
        .iter()
        .filter(|s| s.relation != Relation::Peace || a.war_due_tags.contains(&s.tag))
        .map(|s| s.need)
        .sum();
    let attack: usize = a.quota.values().map(|q| q.1).sum();
    let attackers: u64 = a
        .stretches
        .iter()
        .filter_map(|s| s["attackers"].as_u64())
        .sum();
    let shape = a
        .decisions
        .iter()
        .filter(|d| d["kind"] == "operation_shape")
        .map(|d| {
            format!(
                "{}:{}",
                d["tag"].as_str().unwrap_or(""),
                d["shape"].as_str().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    (charged, seen, need, attack, attackers, shape)
}

#[test]
fn the_recorded_hours_hold_what_they_must_and_fund_the_main_effort() {
    let f = fixture();
    let mut table = Vec::new();
    let mut fails: Vec<String> = Vec::new();
    let sides = [Some(1.0), None];
    for (side, (name, m)) in sides.iter().flat_map(|v| {
        f["moments"]
            .as_object()
            .unwrap()
            .iter()
            .map(move |x| (*v, x))
    }) {
        FOE.with(|c| c.set(side));
        let name = format!("{name} foe_value {:.3}", gr().foe_value);
        let name = name.as_str();
        let (_, m0, a0) = run(m, false, 1.0, None);
        let (w, model, a) = run(m, true, 1.0, None);
        let owned = w.divs.len();
        let (c0, _, n0, k0, x0, s0) = figures(&m0, &a0);
        let (c1, seen, n1, k1, x1, s1) = figures(&model, &a);
        let row = format!("{name}: divs {owned} seen {seen:.0} | charged {c0:.0}->{c1:.0} need {n0}->{n1} attack {k0}->{k1} attackers {x0}->{x1} shape {s0}->{s1} armour {:?} reserve {} free {} front {} covered {:?}",
            a.armour_axis, model.reserve_answer, a.free, a.front.len(), a.covered);
        eprintln!("[balance] {row}");
        for s in model
            .segments
            .iter()
            .filter(|s| s.relation != Relation::Peace || a.war_due_tags.contains(&s.tag))
        {
            eprintln!("[seg] {name} {} {:?} front {} seen {:?} charged {:?} worst {:?} need {} odds {} own {} quota {:?}", s.key, s.relation, s.frontage, s.enemy_seen, s.enemy, s.enemy_worst, s.need, s.need_by_odds, s.own.len(), a.quota.get(&s.key));
        }
        table.push(row);
        // the enemy is counted once: per enemy, the charges sum to what is seen plus its free mass
        let mut per: BTreeMap<&str, (f64, f64, f64)> = BTreeMap::new();
        for s in &model.segments {
            let e = per.entry(s.tag.as_str()).or_default();
            e.0 += s.enemy.unwrap_or(0.0);
            e.1 += s.enemy_seen.unwrap_or(0.0);
            e.2 =
                e.2.max(s.enemy_worst.unwrap_or(0.0) - s.enemy_seen.unwrap_or(0.0));
        }
        for (t, (c, s, u)) in &per {
            chk!(
                fails,
                *c <= s + u + 1.0 + 1e-6,
                "{name}: {t} charged {c:.1} over seen {s:.1} + free mass {u:.1}"
            );
        }
        // the holds of the borders nobody attacks fit the army we have (a border we attack is held
        // by its attackers)
        let quiet: usize = model
            .segments
            .iter()
            .filter(|s| {
                (s.relation != Relation::Peace || a.war_due_tags.contains(&s.tag))
                    && a.quota.get(&s.key).is_none_or(|q| q.1 == 0)
            })
            .map(|s| s.need)
            .sum();
        chk!(
            fails,
            quiet <= owned,
            "{name}: hold need {quiet} of the borders not attacked over {owned} divisions"
        );
        // no border at war or due is left below its hold while divisions go to attacks: the
        // extra attackers an operation shape funds beyond the stretches' own holders (holders that
        // attack from the line they hold take nothing from another border)
        let extra: u64 = a
            .decisions
            .iter()
            .filter(|d| d["kind"] == "operation_shape")
            .flat_map(|d| d["attack"].as_array().cloned().unwrap_or_default())
            .filter_map(|x| x[2].as_u64())
            .sum();
        if extra > 0 {
            let short: Vec<String> = model
                .segments
                .iter()
                .filter_map(|s| {
                    let q = a.quota.get(&s.key)?;
                    let have = q.0 + q.1 + a.covered.get(&s.key).copied().unwrap_or(0);
                    (q.1 == 0 && !a.front_attack.contains_key(&s.key) && have < s.need)
                        .then(|| format!("{} {:?} {have}/{}", s.key, s.relation, s.need))
                })
                .collect();
            chk!(fails, a.hold_shortfall == 0, "{name}: {extra} extra attackers funded while a hold is {} short (below the full need: {short:?})", a.hold_shortfall);
        }
        let _ = k1;
        // at war with the focus enemy and outnumbering it there, the main effort is funded
        let focus_war = model
            .segments
            .iter()
            .any(|s| a.focus.contains(&s.tag) && s.relation == Relation::War);
        if focus_war && owned as f64 > 2.0 * c1 {
            chk!(
                fails,
                x1 > 0,
                "{name}: at war with {owned} against {c1:.0} charged and no attacker"
            );
        }
        // armour goes to the main axis
        if k1 > 0 && w.divs.iter().any(|d| d.fast) {
            let axis = a.armour_axis.clone().unwrap_or_default();
            let fast_on = a
                .task
                .iter()
                .filter(|(d, t)| w.divs[w.div_index[*d]].fast && **t == Task::Attack(axis.clone()))
                .count();
            let fast_elsewhere = a
                .task
                .iter()
                .filter(|(d, t)| {
                    w.divs[w.div_index[*d]].fast && matches!(t, Task::Attack(s) if *s != axis)
                })
                .count();
            chk!(
                fails,
                fast_on >= fast_elsewhere,
                "{name}: {fast_on} fast on the axis {axis}, {fast_elsewhere} elsewhere"
            );
        }
        // nothing material changed: the re-run moves nothing
        let (_, _, again) = run(m, true, 1.0, Some(&a));
        chk!(
            fails,
            again.moved <= owned / 20,
            "{name}: a re-run on the same hour moved {} divisions",
            again.moved
        );
    }
    // the war hours must show what the replaced balance never did: a funded attack
    assert!(
        table.iter().any(|r| !r.contains("attackers 0->0")
            || r.contains("attack 0->0") && !r.contains("->0 shape")),
        "{table:#?}"
    );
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
    eprintln!(
        "[balance superior] charged {c:.0} need {need} attack {attack} shape {shape} {:?} {}",
        a.quota,
        serde_json::to_string(
            &a.decisions
                .iter()
                .filter(|d| d["kind"] == "operation_shape")
                .collect::<Vec<_>>()
        )
        .unwrap()
    );
    let (_, model1, a1) = run(m, true, 1.0, None);
    let (_, _, need1, _, _, _) = figures(&model1, &a1);
    // the extra attackers the shape funds beyond the stretches' own holders
    let extra = |a: &Allocation| -> u64 {
        a.decisions
            .iter()
            .filter(|d| d["kind"] == "operation_shape")
            .flat_map(|d| d["attack"].as_array().cloned().unwrap_or_default())
            .filter_map(|x| x[2].as_u64())
            .sum()
    };
    assert!(
        need >= need1,
        "a stronger enemy never lowers the hold: {need} < {need1}"
    );
    assert!(
        extra(&a) <= extra(&a1),
        "a stronger enemy never raises the attack: {} > {}",
        extra(&a),
        extra(&a1)
    );
    let _ = attack;
}

#[test]
fn nothing_in_the_balance_is_country_specific() {
    // the recorded Polish war hour with every tag renamed: the same quotas under other names
    let f = fixture();
    let m = &f["moments"]["bed677:1939.09.06"];
    let text = serde_json::to_string(m).unwrap();
    let renamed = text
        .replace("\"GER\"", "\"XGR\"")
        .replace(":GER\"", ":XGR\"")
        .replace("\"POL\"", "\"XPL\"")
        .replace(":POL\"", ":XPL\"")
        .replace("\"FRA\"", "\"XFR\"")
        .replace(":FRA\"", ":XFR\"");
    let r: Value = serde_json::from_str(&renamed).unwrap();
    let (_, _, a) = run(m, true, 1.0, None);
    let (_, _, b) = run(&r, true, 1.0, None);
    let q = |a: &Allocation| {
        a.quota
            .iter()
            .map(|(k, q)| {
                (
                    k.replace("POL", "XPL")
                        .replace("FRA", "XFR")
                        .replace("GER", "XGR"),
                    *q,
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(q(&a), q(&b));
}

#[test]
fn explain_the_western_hours() {
    let f = fixture();
    for (name, m) in f["moments"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(k, _)| k.starts_with("camp:1940"))
    {
        FOE.with(|c| c.set(Some(1.0)));
        let (w, model, a) = run(m, true, 1.0, None);
        eprintln!("[explain] {name} divs {} tasks (attack, hold, reserve, front, op, none) {:?} free {} shares {:?} reserve {:?}", w.divs.len(), task_counts(&w, &a), a.free, a.pool_shares, a.reserve);
        for d in a
            .decisions
            .iter()
            .filter(|d| d["kind"] == "operation_shape")
        {
            eprintln!("[explain] {name} shape {d}");
        }
        for s in &a.stretches {
            eprintln!("[explain] {name} stretch {s}");
        }
        for s in model
            .segments
            .iter()
            .filter(|s| s.relation == Relation::War)
        {
            eprintln!("[explain] {name} seg {} terrain {:?} river {:?} forts {:?} planning {} plan_stands {} value {} enemy_attack {:?}", s.key, s.terrain, s.river, s.enemy_forts, s.planning, s.plan_stands, s.value, s.enemy_attack);
        }
    }
}

/// THE SUPERIORITY IS USED OR ITS REFUSAL IS PRICED (the recorded western hours: 235 divisions
/// against 72 to 84 charged, the main enemy held on every stretch with 120 divisions in reserve,
/// while the test asked a funded attack only somewhere). Every recorded hour, renamed too: every
/// enemy at war has its shape row; one we outnumber either is attacked or its row prices the
/// attack with the whole pool and gives its pool share; the divisions without a task at war are
/// at most what the reserve withholds plus what no front's attack gains by (both computed, in the
/// reserve row).
#[test]
fn every_outnumbered_enemy_at_war_is_attacked_or_the_refusal_is_priced() {
    let f = fixture();
    let mut fails: Vec<String> = Vec::new();
    FOE.with(|c| c.set(Some(1.0)));
    for (name, m) in f["moments"].as_object().unwrap() {
        let text = serde_json::to_string(m).unwrap();
        let renamed: Value = serde_json::from_str(
            &text
                .replace("\"FRA\"", "\"XFR\"")
                .replace(":FRA\"", ":XFR\"")
                .replace("\"DEN\"", "\"XDN\"")
                .replace(":DEN\"", ":XDN\""),
        )
        .unwrap();
        for (label, m) in [("", m), (" renamed", &renamed)] {
            let (w, model, a) = run(m, true, 1.0, None);
            let at_war: BTreeSet<&str> = model
                .segments
                .iter()
                .filter(|s| s.relation == Relation::War)
                .map(|s| s.tag.as_str())
                .collect();
            for t in &at_war {
                let row = a
                    .decisions
                    .iter()
                    .find(|d| d["kind"] == "operation_shape" && d["tag"] == *t);
                chk!(
                    fails,
                    row.is_some(),
                    "{name}{label}: no shape row for {t}, at war"
                );
                let Some(row) = row else { continue };
                let charged: f64 = model
                    .segments
                    .iter()
                    .filter(|s| s.tag == *t)
                    .filter_map(|s| s.enemy)
                    .sum();
                if (w.divs.len() as f64) <= charged || row["shape"] != "hold" {
                    continue;
                }
                chk!(fails, row["value_with_whole_pool"].is_number() && row["pool_share"].is_number() && row["candidates"].as_array().is_some_and(|c| c.iter().any(|c| c["shape"] != "hold")),
                    "{name}{label}: {t} outnumbered ({} vs {charged:.0}) and held without a priced attack: {row}", w.divs.len());
            }
            if !at_war.is_empty() {
                let idle = w
                    .divs
                    .iter()
                    .filter(|d| matches!(a.task.get(&d.id), None | Some(Task::Reserve(_))))
                    .count();
                let r = a.reserve.clone().unwrap_or_default();
                let bound = r["withheld"].as_u64().unwrap_or(0) + r["unused"].as_u64().unwrap_or(0);
                eprintln!("[idle] {name}{label} at war: {idle} of {} without a task (bound {bound}: withheld {} + unused {})", w.divs.len(), r["withheld"], r["unused"]);
                chk!(fails, idle as u64 <= bound, "{name}{label}: {idle} divisions without a task at war over the computed bound {bound}");
            }
        }
    }
    assert!(fails.is_empty(), "{fails:#?}");
}

/// THE PREPARATION DEADLOCK (the recorded western hour 1940.05.30: the main enemy at war, 235
/// divisions against 84 charged, its attack worth 0 at planning 0 and the wait credited only
/// where a plan stood; no plan stood because no force was given to it). With the enemy's growth
/// measured from the recorded hours themselves (its seen force 05.24 -> 05.30), the attack that
/// pays once planned and massed is funded now as a preparation (its force, the hour it goes,
/// the value of waiting against attacking at once), or dropped with a numeric reason; never
/// left unpriced because no plan stands.
#[test]
fn an_attack_worth_it_once_planned_is_funded_as_a_preparation() {
    let f = fixture();
    FOE.with(|c| c.set(Some(1.0)));
    let mo = f["moments"].as_object().unwrap();
    let seen_by_tag = |m: &Value| -> BTreeMap<String, f64> {
        let (_, model, _) = run(m, false, 1.0, None);
        let mut t: BTreeMap<String, f64> = BTreeMap::new();
        for s in &model.segments {
            *t.entry(s.tag.clone()).or_default() += s.enemy_seen.unwrap_or(0.0);
        }
        t
    };
    let (before, after) = (
        seen_by_tag(&mo["camp:1940.05.24"]),
        seen_by_tag(&mo["camp:1940.05.30"]),
    );
    let m = &mo["camp:1940.05.30"];
    let p = picture(m, 1.0);
    let mut w = World::from_picture(&p, &TemplateBook::default(), &json!({}));
    for (t, x) in &after {
        let g = (x - before.get(t).copied().unwrap_or(*x)).max(0.0) / 6.0;
        w.enemy_growth.insert(t.clone(), (Some(g), None));
    }
    let fp = FrontParams::default();
    let model = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr());
    let at_war: BTreeSet<String> = model
        .segments
        .iter()
        .filter(|s| s.relation == Relation::War)
        .map(|s| s.tag.clone())
        .collect();
    let focus: BTreeSet<String> = m["focus"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(String::from))
        .collect();
    let ap = AllocParams {
        focus,
        front: front_tasks(&w, &BTreeMap::new()),
        ..AllocParams::default()
    };
    let a = allocate(&w, &model, &fp, &gr(), &ap, &BTreeMap::new(), None, 1);
    let mut fails: Vec<String> = Vec::new();
    for t in &at_war {
        let row = a
            .decisions
            .iter()
            .find(|d| d["kind"] == "operation_shape" && d["tag"] == t.as_str())
            .cloned()
            .unwrap_or_default();
        eprintln!(
            "[prepare] {t} shape {} share {} wait {}",
            row["shape"], row["pool_share"], row["wait"]
        );
        let why = row["wait"]["why"].as_str().unwrap_or("");
        chk!(
            fails,
            !why.contains("no plan stands"),
            "{t}: the wait is still refused because no plan stands: {row}"
        );
        if row["shape"] == "hold" {
            chk!(
                fails,
                why.starts_with("dropped")
                    || why.contains("ready now")
                    || why.starts_with("UNKNOWN"),
                "{t}: held without a priced preparation or a numeric drop: {row}"
            );
        }
        if row["shape"] == "prepare" {
            chk!(
                fails,
                row["go_hour"].is_number()
                    && row["wait"]["prepare_force"].as_u64() > Some(0)
                    && row["wait"]["attack_now_value"].is_number(),
                "{t}: a preparation without its hour, force or the attack-now value: {row}"
            );
        }
    }
    // the main enemy, outnumbered about three to one, is either attacked now or prepared for
    let fra = a
        .decisions
        .iter()
        .find(|d| d["kind"] == "operation_shape" && d["tag"] == "FRA")
        .cloned()
        .unwrap_or_default();
    chk!(
        fails,
        fra["shape"] != "hold" && fra["pool_share"].as_u64() > Some(0),
        "the main enemy is still held with no force: {fra}"
    );
    assert!(fails.is_empty(), "{fails:#?}");
}

/// WHAT A BORDER NEEDS IS WHAT CAN REALLY ATTACK IT (recorded hours: the cut-off border was asked
/// 44 to 58 divisions while 4 or more standing there lost nothing in 18 of 18 wars and fewer lost
/// land in 41 of 41). Per segment the need is printed with its inputs (enemy charged, pinned by
/// our offensives in progress, relief days, need by the time a relief needs, by the odds alone);
/// the moving offensives' pinning never raises a quiet border's charge or need (the same hour
/// with every offensive stopped is the comparison); and the cut-off border of the Polish hours
/// never falls below what the recorded wars showed holds.
#[test]
fn a_border_needs_what_can_really_attack_it_before_its_relief() {
    let f = fixture();
    FOE.with(|c| c.set(Some(1.0)));
    let mut fails: Vec<String> = Vec::new();
    for (name, m) in f["moments"].as_object().unwrap() {
        let p = picture(m, 1.0);
        let w = World::from_picture(&p, &TemplateBook::default(), &json!({}));
        let mut still = w.clone();
        for a in still.armies.iter_mut() {
            a.executing = false;
        }
        let fp = FrontParams::default();
        let model = FrontModel::build(&w, &TemplateBook::default(), &fp, &gr());
        let base = FrontModel::build(&still, &TemplateBook::default(), &fp, &gr());
        let at_stake = |s: &super::front::Segment| {
            s.relation != Relation::Peace
                || m["war_due_tags"]
                    .as_array()
                    .is_some_and(|t| t.iter().any(|x| x == s.tag.as_str()))
        };
        let total: usize = model
            .segments
            .iter()
            .filter(|s| at_stake(s))
            .map(|s| s.need)
            .sum();
        let total_still: usize = base
            .segments
            .iter()
            .filter(|s| at_stake(s))
            .map(|s| s.need)
            .sum();
        eprintln!("[need] {name}: need at war or due {total} (offensives stopped: {total_still})");
        for s in model.segments.iter().filter(|s| at_stake(s)) {
            let Some(b) = base.segments.iter().find(|b| b.key == s.key) else {
                continue;
            };
            eprintln!("[need] {name} {} {:?} front {:.1} seen {:?} charged {:?} pinned {:.1} relief {:?} by_time {:?} by_odds {} need {} (stopped: charged {:?} need {}) moving {}",
                s.key, s.relation, s.frontage, s.enemy_seen, s.enemy, s.enemy_pinned, s.relief_days, s.need_by_time, s.need_by_odds, s.need, b.enemy, b.need, s.offensive_moving);
            if !s.offensive_moving {
                chk!(
                    fails,
                    s.enemy.unwrap_or(0.0) <= b.enemy.unwrap_or(0.0) + 1e-6 && s.need <= b.need,
                    "{name}: {} pinning raised a quiet border: {:?}/{} vs {:?}/{}",
                    s.key,
                    s.enemy,
                    s.need,
                    b.enemy,
                    b.need
                );
            }
            chk!(
                fails,
                s.enemy_seen.unwrap_or(0.0) < 1.0 || s.need >= 1,
                "{name}: {} faces {:?} seen and needs nothing",
                s.key,
                s.enemy_seen
            );
        }
        if name.contains("1939") {
            if let Some(s) = model.segments.iter().find(|s| s.key == "5:POL") {
                chk!(fails, s.need >= 4, "{name}: the cut-off border needs {} (fewer than 4 standing lost land in 41 of 41 recorded wars)", s.need);
            }
        }
    }
    assert!(fails.is_empty(), "{fails:#?}");
}
