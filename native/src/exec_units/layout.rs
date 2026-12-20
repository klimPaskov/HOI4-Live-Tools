//! The army layout as a target reached once and then left alone: divisions outside every army
//! are folded into an army standing where they are; a new army is created only while the
//! armies the read shows (and the creations still unsettled) are fewer than the own divisions
//! need at the planned army size, a bounded number a game day, the biggest stacks first. An
//! army whose battle plan is drawn or executing is not reshaped (its divisions keep their
//! planning bonus).

use serde_json::Value;

use super::core_draft::{GameHour, DAY};
use super::world::{StateId, World};

/// The layout's plan keys (`units.layout`), each optional.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutParams {
    /// army creations posted in one game day at most
    pub creates_per_day: usize,
    /// divisions one army is planned to lead: the armies wanted are the own divisions over it
    pub divisions_per_army: usize,
    /// game days a settled creation waits before the read's lack of an army there may create again
    pub recreate_days: f64,
    /// no merge or detach names an army whose plan is drawn or executing
    pub keep_planned_armies: bool,
}

impl Default for LayoutParams {
    fn default() -> Self {
        LayoutParams {
            creates_per_day: 2,
            divisions_per_army: 24,
            recreate_days: 7.0,
            keep_planned_armies: true,
        }
    }
}

impl LayoutParams {
    pub fn from_plan(plan: &Value) -> LayoutParams {
        let d = LayoutParams::default();
        let l = &plan["units"]["layout"];
        LayoutParams {
            creates_per_day: l["creates_per_day"]
                .as_u64()
                .map_or(d.creates_per_day, |v| v as usize),
            divisions_per_army: l["divisions_per_army"]
                .as_u64()
                .map_or(d.divisions_per_army, |v| (v as usize).max(1)),
            recreate_days: l["recreate_days"]
                .as_f64()
                .map_or(d.recreate_days, |v| v.max(0.0)),
            keep_planned_armies: l["keep_planned_armies"]
                .as_bool()
                .unwrap_or(d.keep_planned_armies),
        }
    }
    /// the settle of a creation in game hours
    pub fn recreate_hours(&self) -> GameHour {
        (self.recreate_days * DAY as f64).round() as GameHour
    }
}

/// What the layout does with the divisions outside every army in one state.
#[derive(Clone, Debug, PartialEq)]
pub enum Fold {
    /// an army stands there: they join it
    Assign(StateId),
    /// no army there and the layout lacks one: a new army of them
    Create(StateId),
    /// no army there and the layout is complete: they join the standing army with most room
    /// (by command; an army whose plan stands last)
    Join(StateId, String),
    /// no army there, no army with room and today's creations spent: they wait
    Wait(StateId, String),
}

/// An army whose battle plan is drawn or executing. At peace a bare front (no line under it) is
/// where the army stands, not a plan: it does not keep the army from being reshaped (the
/// peacetime lines of `spread` would otherwise hold every structure change until the war).
pub fn planned(w: &World, army: &str) -> bool {
    w.army_index.get(army).is_some_and(|i| {
        let a = &w.armies[*i];
        a.executing
            || (!a.orders.is_empty()
                && (!w.enemies.is_empty()
                    || a.orders
                        .iter()
                        .any(|o| o.kind != "front" || !o.children.is_empty())))
    })
}

/// The armies the own divisions need at the planned army size (at least one when any stands).
pub fn armies_wanted(w: &World, p: &LayoutParams) -> usize {
    if w.divs.is_empty() {
        return 0;
    }
    w.divs.len().div_ceil(p.divisions_per_army.max(1))
}

/// The folds of this pass. `unsettled` is the creations posted and not yet seen in the read
/// (they count as armies), `created_today` the creations posted in the last game day.
pub fn unassigned(
    w: &World,
    p: &LayoutParams,
    unsettled: usize,
    created_today: usize,
) -> Vec<Fold> {
    unassigned_sided(
        w,
        p,
        unsettled,
        created_today,
        &std::collections::BTreeMap::new(),
    )
}

/// `unassigned` by border side (`alloc::state_sides`): divisions on one side join only an army of
/// that side (or an interior one), never an army of the other: a war bed's first layout put 14
/// French-border and 9 Polish-border divisions into one army, and the cover went with the attack.
/// With no army of its side with room, the state gets a new army while the day's creations allow.
pub fn unassigned_sided(
    w: &World,
    p: &LayoutParams,
    unsettled: usize,
    created_today: usize,
    sides: &std::collections::BTreeMap<StateId, super::alloc::Side>,
) -> Vec<Fold> {
    use super::alloc::{army_side, sides_join, Side};
    let mut states = super::theatre::unassigned_states(w);
    // the biggest stacks first: an army is formed where most divisions wait
    states.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let standing = w.armies.iter().filter(|a| !a.divs.is_empty()).count();
    let wanted = armies_wanted(w, p);
    let mut creates = 0usize;
    let mut out = Vec::new();
    let mut joined: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut took: std::collections::BTreeMap<String, Side> = std::collections::BTreeMap::new();
    let cap = |a: &super::world::Army| {
        if a.limit > 0 {
            a.limit as usize
        } else {
            p.divisions_per_army
        }
    };
    for (state, n) in states {
        let side = sides.get(&state).copied().unwrap_or(Side::Interior);
        // FOLDED ONLY INTO AN ARMY WITH ROOM (a war bed: the divisions of two Polish border states
        // were assigned hourly to the army standing there, at its general's limit; the game refused
        // army_full several hundred times, no second army formed on that border, no group could
        // form there and the operation's planning stayed 0): an army standing in the state takes
        // them only while it has room; a full one leaves them to a join or a new army
        let room_here = w.armies.iter().find(|a| {
            a.states.contains_key(&state)
                && !a.divs.is_empty()
                && cap(a) > a.divs.len() + joined.get(&a.name).copied().unwrap_or(0)
        });
        if let Some(a) = room_here {
            *joined.entry(a.name.clone()).or_default() += n;
            out.push(Fold::Assign(state));
            continue;
        }
        let complete = standing + unsettled + creates >= wanted;
        // an army posted and not yet read, or created in this pass, has room for them
        let any_room = unsettled + creates > 0
            || w.armies.iter().any(|a| {
                !a.divs.is_empty()
                    && cap(a) > a.divs.len() + joined.get(&a.name).copied().unwrap_or(0)
            });
        if complete || created_today + creates >= p.creates_per_day {
            let best = w
                .armies
                .iter()
                .filter(|a| !a.divs.is_empty())
                // (an interior army takes the side of the first border state it is given this pass:
                // a war bed's army formed behind the line took a Polish and a French state at once)
                .filter(|a| sides_join(side, *took.get(&a.name).unwrap_or(&army_side(w, a, sides))))
                .map(|a| {
                    (
                        a,
                        cap(a).saturating_sub(a.divs.len() + *joined.get(&a.name).unwrap_or(&0)),
                    )
                })
                .filter(|(_, room)| *room > 0)
                .max_by(|(a, ra), (b, rb)| {
                    (!planned(w, &a.name))
                        .cmp(&!planned(w, &b.name))
                        .then(ra.cmp(rb))
                        .then(b.name.cmp(&a.name))
                });
            if let Some((army, _)) = best {
                if side != Side::Interior && army_side(w, army, sides) == Side::Interior {
                    took.entry(army.name.clone()).or_insert(side);
                }
                *joined.entry(army.name.clone()).or_default() += n;
                out.push(Fold::Join(state, army.name.clone()));
            } else if (side != Side::Interior || !any_room)
                && created_today + creates < p.creates_per_day
            {
                // A FULL LAYOUT IS NOT A COMPLETE ONE (a campaign record: 10 divisions of no army
                // in one state, the army there full, no army created because the count of armies
                // reached divisions / army size): with no army of any side left with room, the
                // divisions get a new army within the day's creations, interior ones too
                creates += 1;
                out.push(Fold::Create(state));
            } else if side != Side::Interior {
                out.push(Fold::Wait(state, format!("no army of its border side ({side:?}) has room and {} army creations today already (bound {})", created_today + creates, p.creates_per_day)));
            } else if complete {
                out.push(Fold::Wait(state, format!("the layout is complete ({} armies for {} divisions at {} an army) and no army has room",
                    standing + unsettled + creates, w.divs.len(), p.divisions_per_army)));
            } else {
                out.push(Fold::Wait(
                    state,
                    format!(
                        "{} army creations today already (bound {})",
                        created_today + creates,
                        p.creates_per_day
                    ),
                ));
            }
        } else {
            creates += 1;
            out.push(Fold::Create(state));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::world::{Army, Div};
    use serde_json::json;

    /// `stacks` divisions outside every army in states 1..; `armies` armies of `per` divisions
    fn world(stacks: &[usize], armies: usize, per: usize) -> World {
        let mut w = World::default();
        for (k, n) in stacks.iter().enumerate() {
            for j in 0..*n {
                let i = w.divs.len();
                w.divs.push(Div {
                    id: format!("u{k}-{j}"),
                    state: Some(k as u32 + 1),
                    ..Default::default()
                });
                w.div_index.insert(w.divs[i].id.clone(), i);
                w.unassigned.insert(i);
            }
        }
        for a in 0..armies {
            let name = format!("A{a}");
            let mut army = Army {
                name: name.clone(),
                limit: 24,
                ..Default::default()
            };
            for j in 0..per {
                let i = w.divs.len();
                w.divs.push(Div {
                    id: format!("{name}-{j}"),
                    army: Some(name.clone()),
                    state: Some(100 + a as u32),
                    ..Default::default()
                });
                army.divs.push(i);
            }
            army.states.insert(100 + a as u32, per as u32);
            w.army_index.insert(name, w.armies.len());
            w.armies.push(army);
        }
        w
    }

    fn creates(f: &[Fold]) -> usize {
        f.iter().filter(|x| matches!(x, Fold::Create(_))).count()
    }

    /// The refused bed (v1203war 677fb02a, decision_record cause unassigned:54 / unassigned:74,
    /// 143 refusals army_full): divisions waiting in a state where only a full army stands are
    /// never assigned to it; they join an army with room or a new army forms on their side.
    #[test]
    fn divisions_beside_a_full_army_never_fold_into_it() {
        let p = LayoutParams::default();
        // state 1: 3 waiting; the army A0 stands there at its limit of 24
        let mut w = world(&[3], 1, 24);
        w.armies[0].states.insert(1, 1);
        let f = unassigned(&w, &p, 0, 0);
        assert!(!f.iter().any(|x| matches!(x, Fold::Assign(_))), "{f:?}");
        assert!(
            f.iter()
                .any(|x| matches!(x, Fold::Create(1) | Fold::Join(1, _))),
            "{f:?}"
        );
        // with room the army standing there takes them
        let mut w = world(&[3], 1, 10);
        w.armies[0].states.insert(1, 1);
        assert_eq!(unassigned(&w, &p, 0, 0), vec![Fold::Assign(1)]);
    }

    #[test]
    fn divisions_no_full_army_can_take_get_a_new_army_though_the_count_is_reached() {
        // three armies at their generals' limit of 20 (the count the divisions need at the planned
        // size is reached) and 10 divisions of no army in an interior state: a new army forms
        // there, within the day's bound
        let p = LayoutParams::default();
        let mut w = world(&[10], 3, 20);
        for a in &mut w.armies {
            a.limit = 20;
        }
        assert_eq!(armies_wanted(&w, &p), 3);
        let f = unassigned(&w, &p, 0, 0);
        assert_eq!(f, vec![Fold::Create(1)], "{f:?}");
        assert_eq!(
            creates(&unassigned(&w, &p, 0, p.creates_per_day)),
            0,
            "the day's bound holds"
        );
    }

    #[test]
    fn a_start_without_armies_creates_only_what_the_divisions_need_a_few_a_day() {
        // twenty-two states of scattered divisions (a start's shape: one army per state before)
        let w = world(&[3; 22], 0, 0);
        let p = LayoutParams::default();
        assert_eq!(armies_wanted(&w, &p), 3);
        let f = unassigned(&w, &p, 0, 0);
        assert_eq!(creates(&f), 2, "{f:?}");
        // the next pass with both still unsettled: today's bound holds
        assert_eq!(creates(&unassigned(&w, &p, 2, 2)), 0);
        // a day later, both settled into the read: one more reaches the target, then none
        assert_eq!(creates(&unassigned(&w, &p, 2, 0)), 1);
        assert_eq!(creates(&unassigned(&w, &p, 3, 0)), 0);
        // once armies stand, the other states' divisions join them by command, never a new army
        let w = world(&[3; 22], 3, 1);
        let f = unassigned(&w, &p, 0, 0);
        assert_eq!(creates(&f), 0, "{f:?}");
        assert_eq!(f.iter().filter(|x| matches!(x, Fold::Join(..))).count(), 22);
    }

    #[test]
    fn standing_armies_take_their_states_divisions_and_no_army_is_recreated() {
        let mut w = world(&[2], 2, 20);
        // the unassigned stand where A0 stands: they join it
        for d in w.divs.iter_mut().filter(|d| d.army.is_none()) {
            d.state = Some(100);
        }
        let f = unassigned(&w, &LayoutParams::default(), 0, 0);
        assert_eq!(f, vec![Fold::Assign(100)]);
    }

    #[test]
    fn an_executing_operations_ticks_create_no_more_than_the_missing_armies() {
        // a war bed's shape: armies executing a plan, a few scattered divisions outside them,
        // the lane asked every hour for many game days
        let mut w = world(&[1, 1, 2], 3, 20);
        for a in w.armies.iter_mut() {
            a.executing = true;
        }
        let p = LayoutParams::default();
        let missing = armies_wanted(&w, &p).saturating_sub(3);
        let mut sent: Vec<GameHour> = Vec::new();
        for hour in 0..(30 * DAY) {
            let today = sent.iter().filter(|h| hour - **h < DAY).count();
            let n = creates(&unassigned(&w, &p, sent.len(), today));
            sent.extend(std::iter::repeat_n(hour, n));
        }
        assert!(
            sent.len() <= missing,
            "{} creations for {missing} missing armies",
            sent.len()
        );
        assert!(planned(&w, "A0"));
    }

    /// A war bed's first layout: a cover state's divisions joined the army on the attack's border.
    /// By side, each state joins an army of its own side; with none of its side with room, a new army
    /// while the day's creations allow, else it waits; never an army of the other side.
    #[test]
    fn divisions_join_only_an_army_of_their_border_side() {
        use crate::exec_units::alloc::Side;
        let w = world(&[3, 3], 2, 5);
        let p = LayoutParams::default();
        let sides = std::collections::BTreeMap::from([
            (1, Side::Attack),
            (2, Side::Screen),
            (100, Side::Attack),
            (101, Side::Screen),
        ]);
        // the layout complete and no creation left today: joins only
        let f = unassigned_sided(&w, &p, 10, p.creates_per_day, &sides);
        assert!(
            f.contains(&Fold::Join(1, "A0".into())) && f.contains(&Fold::Join(2, "A1".into())),
            "{f:?}"
        );
        // without sides the bigger room takes both (the old layout)
        let f = unassigned(&w, &p, 10, p.creates_per_day);
        assert_eq!(
            f.iter().filter(|x| matches!(x, Fold::Join(..))).count(),
            2,
            "{f:?}"
        );
        // only an attack army stands: the cover state gets its own army, or waits for one
        let w = world(&[3, 3], 1, 5);
        let f = unassigned_sided(&w, &p, 10, 0, &sides);
        assert!(
            f.contains(&Fold::Join(1, "A0".into())) && f.contains(&Fold::Create(2)),
            "{f:?}"
        );
        let f = unassigned_sided(&w, &p, 10, p.creates_per_day, &sides);
        assert!(f.iter().any(|x| matches!(x, Fold::Wait(2, _))), "{f:?}");
        assert!(!f.contains(&Fold::Join(2, "A0".into())));
        // an army behind the line takes the side of the first border state it is given, never both
        let w = world(&[3, 3], 1, 5);
        let inner = std::collections::BTreeMap::from([(1, Side::Attack), (2, Side::Screen)]);
        let f = unassigned_sided(&w, &p, 10, p.creates_per_day, &inner);
        assert!(
            f.contains(&Fold::Join(1, "A0".into())) && !f.contains(&Fold::Join(2, "A0".into())),
            "{f:?}"
        );
    }

    #[test]
    fn plan_keys_set_the_bounds() {
        let p = LayoutParams::from_plan(
            &json!({"units": {"layout": {"creates_per_day": 0, "divisions_per_army": 12, "recreate_days": 2, "keep_planned_armies": false}}}),
        );
        assert_eq!(
            (
                p.creates_per_day,
                p.divisions_per_army,
                p.recreate_hours(),
                p.keep_planned_armies
            ),
            (0, 12, 48, false)
        );
        assert_eq!(creates(&unassigned(&world(&[5], 0, 0), &p, 0, 0)), 0);
        assert_eq!(LayoutParams::from_plan(&json!({})), LayoutParams::default());
    }
}
