//! Piece 4: the assumption watch. A goal or an operation declares what it rests on; each hour every
//! declared assumption is checked against the estimate, and a contradicted one comes back with its
//! evidence and how sure the contradiction is ("certain": the band's floor breaks it; "likely": the mean
//! or an intent at p >= its threshold does).
//!
//! Predicates (in `exec_core::Assumption.predicate`; the `enemy_` ones are checked here):
//!
//! | predicate | broken when |
//! |---|---|
//! | `enemy_force_at_most:<tag or *>:<own state or segment key>:<n>` | band lo > n (certain) or mean > n (likely) |
//! | `enemy_total_at_most:<tag>:<n>` | the force's total lo > n (certain) or mean > n (likely) |
//! | `enemy_no_landing:<own state or *>` | a naval-invasion intent there at p >= 0.3, or a coastal loss by sea |
//! | `enemy_stays_out:<tag>` | the tag at war (certain) or a join/declare intent at p >= 0.5 (likely) |
//! | `enemy_air_absent:<region id or name>` | enemy air power seen there |
//! | `enemy_not_attacking:<segment key>` | an attack intent at p >= 0.5 (likely) or the enemy attacking it (certain) |

use super::intent::IntentKind;
use super::{Estimate, View};
use crate::exec_core::Assumption;

#[derive(Clone, Debug, PartialEq)]
pub struct Broken {
    pub id: String,
    pub owner: String,
    pub predicate: String,
    /// "certain" or "likely"
    pub certainty: &'static str,
    pub evidence: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pred {
    ForceAtMost {
        tag: Option<String>,
        place: String,
        n: f64,
    },
    TotalAtMost {
        tag: String,
        n: f64,
    },
    NoLanding {
        state: Option<u32>,
    },
    StaysOut {
        tag: String,
    },
    AirAbsent {
        region: String,
    },
    NotAttacking {
        segment: String,
    },
}

pub fn parse(pred: &str) -> Option<Pred> {
    let parts: Vec<&str> = pred.split(':').collect();
    let star = |s: &str| if s == "*" { None } else { Some(s.to_string()) };
    match parts.as_slice() {
        ["enemy_force_at_most", tag, rest @ .., n] if !rest.is_empty() => Some(Pred::ForceAtMost {
            tag: star(tag),
            place: rest.join(":"),
            n: n.parse().ok()?,
        }),
        ["enemy_total_at_most", tag, n] => Some(Pred::TotalAtMost {
            tag: tag.to_string(),
            n: n.parse().ok()?,
        }),
        ["enemy_no_landing", s] => Some(Pred::NoLanding {
            state: if *s == "*" {
                None
            } else {
                Some(s.parse().ok()?)
            },
        }),
        ["enemy_stays_out", t] => Some(Pred::StaysOut { tag: t.to_string() }),
        ["enemy_air_absent", r @ ..] if !r.is_empty() => Some(Pred::AirAbsent {
            region: r.join(":"),
        }),
        ["enemy_not_attacking", seg @ ..] if !seg.is_empty() => Some(Pred::NotAttacking {
            segment: seg.join(":"),
        }),
        _ => None,
    }
}

fn r1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Check every `enemy_` assumption; the others are the core's (plan predicates).
pub fn check(assumptions: &[Assumption], est: &Estimate, view: Option<&View>) -> Vec<Broken> {
    let mut out = Vec::new();
    for a in assumptions {
        let Some(pred) = parse(&a.predicate) else {
            continue;
        };
        let mut hit = |certainty: &'static str, evidence: Vec<String>| {
            out.push(Broken {
                id: a.id.clone(),
                owner: a.owner.clone(),
                predicate: a.predicate.clone(),
                certainty,
                evidence,
            });
        };
        match pred {
            Pred::ForceAtMost { tag, place, n } => {
                let (lo, mean, ev) = est
                    .segments
                    .iter()
                    .filter(|s| tag.as_ref().is_none_or(|t| *t == s.tag))
                    .filter(|s| s.key == place || s.own_state.to_string() == place)
                    .fold((0.0, 0.0, Vec::new()), |mut acc, s| {
                        acc.0 += s.band.lo;
                        acc.1 += s.band.mean;
                        acc.2.push(format!(
                            "{}: seen {} remembered {} mean {}",
                            s.key,
                            r1(s.seen),
                            r1(s.remembered),
                            r1(s.band.mean)
                        ));
                        acc
                    });
                if lo > n {
                    hit("certain", ev);
                } else if mean > n {
                    hit("likely", ev);
                }
            }
            Pred::TotalAtMost { tag, n } => {
                if let Some(f) = est.forces.iter().find(|f| f.tag == tag) {
                    let ev = vec![format!(
                        "{tag}: total lo {} mean {} hi {}",
                        r1(f.total.lo),
                        r1(f.total.mean),
                        r1(f.total.hi)
                    )];
                    if f.total.lo > n {
                        hit("certain", ev);
                    } else if f.total.mean > n {
                        hit("likely", ev);
                    }
                }
            }
            Pred::NoLanding { state } => {
                let bad: Vec<String> = est
                    .intents
                    .iter()
                    .filter(|i| i.kind == IntentKind::NavalInvasion && i.p >= 0.3)
                    .filter(|i| state.is_none_or(|s| i.states.contains(&s)))
                    .map(|i| format!("{} p={:.2}", i.id, i.p))
                    .collect();
                if !bad.is_empty() {
                    hit("likely", bad);
                }
            }
            Pred::StaysOut { tag } => {
                if view.is_some_and(|v| v.enemies.contains(&tag)) {
                    hit("certain", vec![format!("{tag} at war with us")]);
                } else {
                    let bad: Vec<String> = est
                        .intents
                        .iter()
                        .filter(|i| {
                            matches!(
                                i.kind,
                                IntentKind::Join | IntentKind::Declare | IntentKind::ThroughNeutral
                            )
                        })
                        .filter(|i| {
                            i.p >= 0.5 && (i.actor == tag || i.target == format!("country:{tag}"))
                        })
                        .map(|i| format!("{} p={:.2}", i.id, i.p))
                        .collect();
                    if !bad.is_empty() {
                        hit("likely", bad);
                    }
                }
            }
            Pred::AirAbsent { region } => {
                if let Some(v) = view {
                    for r in v
                        .air
                        .iter()
                        .filter(|r| r.id.to_string() == region || r.name == region)
                    {
                        if r.enemy > 0.0 {
                            hit(
                                "certain",
                                vec![format!("enemy air power {} over {}", r1(r.enemy), r.name)],
                            );
                        }
                    }
                }
            }
            Pred::NotAttacking { segment } => {
                if let Some(i) = est
                    .intents
                    .iter()
                    .find(|i| i.kind == IntentKind::Attack && i.target == segment)
                {
                    let attacking = i
                        .evidence
                        .iter()
                        .any(|e| e.fact == "enemy_attacking_here_72h");
                    if attacking {
                        hit(
                            "certain",
                            vec![format!("{} enemy attacking (battles in 72 h)", i.id)],
                        );
                    } else if i.p >= 0.5 {
                        hit("likely", vec![format!("{} p={:.2}", i.id, i.p)]);
                    }
                }
            }
        }
    }
    out
}
