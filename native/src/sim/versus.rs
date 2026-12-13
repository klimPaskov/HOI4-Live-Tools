//! The armour check both ways (DESIGN 3.1 `versus`, build step 2): our piercing against the
//! enemy's armour and theirs against ours, as the tiers of `NMilitary.PIERCING_THRESHOLDS`; the
//! enemy from given numbers, a file template, or the SEEN store (the largest armour and the
//! largest piercing our battles have shown). When our tier is below full damage, the cheapest
//! fixes the files offer: a support company or a battalion our technologies unlock, or the
//! technology that enables a better gun of an archetype the template already carries.
use super::{compute, division, fmt, seen, Game, Question};
use crate::error::Result;
use serde_json::{json, Map, Value};

/// A resolved enemy for the check.
#[derive(Clone, Debug)]
pub struct Enemy {
    pub armor: f64,
    pub armor_from: String,
    pub piercing: f64,
    pub piercing_from: String,
    /// seen templates the files could not resolve
    pub unresolved: Vec<String>,
    pub seen: usize,
}

/// The seen store's templates resolved from each country's history files at its history start;
/// pure. None when nothing seen resolves.
pub fn from_seen(g: &Game, store: &seen::Store) -> Option<Enemy> {
    let mut best_a: Option<(f64, String)> = None;
    let mut best_p: Option<(f64, String)> = None;
    let mut unresolved = Vec::new();
    for s in store.values() {
        let label = format!(
            "{}/{} (battle {}, {})",
            s.tag, s.template, s.last_battle, s.last_seen
        );
        let mut a = Map::new();
        a.insert("country".into(), json!(s.tag));
        a.insert("state".into(), json!("start"));
        let d = super::resolve(None, g, &json!(s.template), &a, false)
            .ok()
            .and_then(|q| compute(g, &q).ok())
            .map(|r| r.0);
        let Some(d) = d else {
            unresolved.push(format!("{}/{}", s.tag, s.template));
            continue;
        };
        if !d.armor.is_nan() && best_a.as_ref().is_none_or(|b| d.armor > b.0) {
            best_a = Some((d.armor, label.clone()));
        }
        if !d.piercing.is_nan() && best_p.as_ref().is_none_or(|b| d.piercing > b.0) {
            best_p = Some((d.piercing, label));
        }
    }
    let (a, p) = (best_a?, best_p?);
    Some(Enemy {
        armor: a.0,
        armor_from: a.1,
        piercing: p.0,
        piercing_from: p.1,
        unresolved,
        seen: store.len(),
    })
}

/// (our tier, their tier, full damage value) from the defines; None when a define is missing.
pub fn tiers(g: &Game, ours: &division::Division, e: &Enemy) -> Option<(f64, f64, f64)> {
    let t = g.defines.nums(super::THRESHOLDS)?;
    let v = g.defines.nums(super::DAMAGE)?;
    let full = v.first().copied()?;
    Some((
        division::pierce_tier(ours.piercing, e.armor, &t, &v),
        division::pierce_tier(e.piercing, ours.armor, &t, &v),
        full,
    ))
}

/// One fix: what changes, the piercing and tier it gives, the IC and width it adds.
#[derive(Clone, Debug, PartialEq)]
pub struct Fix {
    pub change: String,
    pub piercing: f64,
    pub tier: f64,
    pub ic_added: f64,
    pub width_added: f64,
}

/// The fixes that raise our piercing against `armor`, from the files: one support company or one
/// battalion our technologies unlock (and whose equipment they enable), or the next better
/// equipment of an archetype the template carries with the technology that enables it. Those
/// reaching full damage first, then by IC added; at most `top`. Pure.
pub fn fixes(g: &Game, q: &Question, armor: f64, top: usize) -> Vec<Fix> {
    let (Some(t), Some(v)) = (
        g.defines.nums(super::THRESHOLDS),
        g.defines.nums(super::DAMAGE),
    ) else {
        return Vec::new();
    };
    let Ok((base, _, _)) = compute(g, q) else {
        return Vec::new();
    };
    let tier = |p: f64| division::pierce_tier(p, armor, &t, &v);
    let base_tier = tier(base.piercing);
    let mut out: Vec<Fix> = Vec::new();
    let try_q = |change: String, q2: Question, out: &mut Vec<Fix>| {
        if let Ok((d, _, _)) = compute(g, &q2) {
            if d.piercing > base.piercing + 1e-9 && tier(d.piercing) > base_tier {
                out.push(Fix {
                    change,
                    piercing: d.piercing,
                    tier: tier(d.piercing),
                    ic_added: d.ic - base.ic,
                    width_added: d.width - base.width,
                });
            }
        }
    };
    let enabled = |unit: &str| {
        g.data.units.get(unit).is_some_and(|u| {
            u.need.iter().all(|(need, _)| {
                let arch = g.data.archetype(need);
                q.equipment.contains_key(arch)
                    || q.held_designs.contains_key(arch)
                    || g.data.newest(arch, &q.techs).is_some()
            })
        })
    };
    for (name, u) in &g.data.units {
        if !g.data.unit_unlocked(name, &q.techs) || !enabled(name) || u.need.is_empty() {
            continue;
        }
        let mut q2 = q.clone();
        if u.support {
            if q.support.contains(name) {
                continue;
            }
            q2.support.push(name.clone());
            try_q(format!("add support company {name}"), q2, &mut out);
        } else {
            q2.battalions.push(name.clone());
            try_q(format!("add one {name} battalion"), q2, &mut out);
        }
    }
    // the next better equipment of an archetype the template already needs
    let mut archs: Vec<String> = Vec::new();
    for b in q.battalions.iter().chain(&q.support) {
        for (need, _) in g
            .data
            .units
            .get(b)
            .map(|u| u.need.as_slice())
            .unwrap_or(&[])
        {
            let a = g.data.archetype(need).to_string();
            if !archs.contains(&a) {
                archs.push(a);
            }
        }
    }
    for arch in archs {
        let mut cands: Vec<(&String, f64)> = g
            .data
            .equipment
            .iter()
            .filter(|(k, e)| {
                !e.is_archetype
                    && g.data.archetype(k) == arch
                    && !g.data.enabling_techs(k).is_empty()
            })
            .map(|(k, e)| (k, e.year))
            .collect();
        cands.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(b.0)));
        let held = g.data.newest(&arch, &q.techs);
        let held_year = held
            .as_ref()
            .and_then(|k| g.data.equipment.get(k))
            .map_or(f64::NEG_INFINITY, |e| e.year);
        if let Some((k, _)) = cands.into_iter().find(|(_, y)| *y > held_year) {
            let mut q2 = q.clone();
            q2.equipment.insert(arch.clone(), k.clone());
            q2.held_designs.remove(&arch);
            let techs = g.data.enabling_techs(k).join(" or ");
            try_q(format!("research {techs} ({arch} -> {k})"), q2, &mut out);
        }
    }
    out.sort_by(|a, b| {
        b.tier
            .total_cmp(&a.tier)
            .then(a.ic_added.total_cmp(&b.ic_added))
            .then(a.change.cmp(&b.change))
    });
    out.truncate(top);
    out
}

pub fn fix_json(f: &Fix) -> Value {
    json!({"change": f.change, "piercing": f.piercing, "tier": f.tier,
        "ic_added": (f.ic_added * 100.0).round() / 100.0, "width_added": f.width_added})
}

/// The versus line and its structured detail.
pub fn check(
    g: &Game,
    q: &Question,
    ours: &division::Division,
    e: &Enemy,
) -> Result<(String, Value)> {
    let Some((ot, tt, full)) = tiers(g, ours, e) else {
        return Ok((
            format!(
                "unknown_define {} / {}: no piercing tiers",
                super::THRESHOLDS,
                super::DAMAGE
            ),
            Value::Null,
        ));
    };
    let mut line = format!(
        "our pierce {} vs armour {} of {}: {} of our damage; their pierce {} of {} vs our armour {}: {} of theirs",
        fmt(ours.piercing), fmt(e.armor), e.armor_from, fmt(ot),
        fmt(e.piercing), e.piercing_from, fmt(ours.armor), fmt(tt)
    );
    let fx = if ot < full {
        fixes(g, q, e.armor, 3)
    } else {
        Vec::new()
    };
    if !fx.is_empty() {
        line.push_str(&format!(
            "; cheapest fixes: {}",
            fx.iter()
                .map(|f| format!(
                    "{} (pierce {}, tier {}, IC {:+.1}/div, width {:+})",
                    f.change,
                    fmt(f.piercing),
                    fmt(f.tier),
                    f.ic_added,
                    f.width_added
                ))
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    if !e.unresolved.is_empty() {
        line.push_str(&format!(
            "; seen but not in the files (composition unknown): {}",
            e.unresolved.join(", ")
        ));
    }
    let detail = json!({"our_tier": ot, "their_tier": tt, "full": full,
        "our_piercing": ours.piercing, "our_armor": ours.armor,
        "enemy_armor": e.armor, "enemy_armor_from": e.armor_from,
        "enemy_piercing": e.piercing, "enemy_piercing_from": e.piercing_from,
        "seen": e.seen, "unresolved": e.unresolved,
        "fixes": fx.iter().map(fix_json).collect::<Vec<_>>()});
    Ok((line, detail))
}
