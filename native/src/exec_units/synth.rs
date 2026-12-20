//! Synthetic worlds for tests and the scale bench: no country, state or date of the real game,
//! only shapes (a line of own states against a line of enemy states, armies of a limit, groups).

use serde_json::{json, Value};

use super::core_draft::Picture;
use super::world::{Army, Div, Group, Prov, StateInfo, World};

pub const PLAYER: &str = "P";

fn div(id: String, army: Option<String>, state: u32, province: u32) -> Div {
    Div {
        id,
        army,
        province: Some(province),
        state: Some(state),
        org: 1.0,
        strength: 1.0,
        supply: 1.0,
        read: true,
        plan_order: Some(0),
        ..Default::default()
    }
}

/// Own states with division counts, their states (state, tag, enemy seen), adjacencies.
/// Tags starting with 'N' are at peace; every other tag is at war with us. No map provinces.
pub fn two_borders(
    own: &[(u32, usize)],
    theirs: &[(u32, &str, Option<f64>)],
    adj: &[(u32, u32)],
) -> World {
    let mut w = World {
        player: Some(PLAYER.into()),
        ..Default::default()
    };
    let mut army = Army {
        name: "A0".into(),
        limit: 24,
        ..Default::default()
    };
    for (s, n) in own {
        w.states.insert(
            *s,
            StateInfo {
                id: *s,
                controller: Some(PLAYER.into()),
                owner: Some(PLAYER.into()),
                ..Default::default()
            },
        );
        for k in 0..*n {
            let i = w.divs.len();
            w.divs
                .push(div(format!("d{s}-{k}"), Some("A0".into()), *s, *s * 100));
            w.div_index.insert(w.divs[i].id.clone(), i);
            army.divs.push(i);
        }
    }
    for (s, tag, seen) in theirs {
        w.states.insert(
            *s,
            StateInfo {
                id: *s,
                controller: Some(tag.to_string()),
                owner: Some(tag.to_string()),
                enemy_divs: *seen,
                vp: 5.0,
                ..Default::default()
            },
        );
        if !tag.starts_with('N') {
            w.enemies.insert(tag.to_string());
            w.hostile.insert(tag.to_string());
        }
    }
    for (a, b) in adj {
        w.adj.entry(*a).or_default().insert(*b);
        w.adj.entry(*b).or_default().insert(*a);
    }
    w.army_index.insert("A0".into(), 0);
    w.armies.push(army);
    w
}

/// A front of `pairs` own states against `pairs` enemy states (tag "E"), each state with three
/// provinces of which two touch the state across; `divisions` own divisions spread over the own
/// states, in armies of 24 and groups of 5; the enemy shows `enemy_per_state` per state; every
/// fourth own state has a battle. Used by the scale bench (50..1,200 divisions).
pub fn line(pairs: u32, divisions: usize, enemy_per_state: f64) -> World {
    let mut w = World {
        player: Some(PLAYER.into()),
        ..Default::default()
    };
    let pairs = pairs.max(1);
    for k in 0..pairs {
        let (o, e) = (1 + k, 1001 + k);
        w.states.insert(
            o,
            StateInfo {
                id: o,
                controller: Some(PLAYER.into()),
                owner: Some(PLAYER.into()),
                ..Default::default()
            },
        );
        w.states.insert(
            e,
            StateInfo {
                id: e,
                controller: Some("E".into()),
                owner: Some("E".into()),
                enemy_divs: Some(enemy_per_state),
                vp: (k % 5) as f64 * 3.0,
                ..Default::default()
            },
        );
        w.adj.entry(o).or_default().insert(e);
        w.adj.entry(e).or_default().insert(o);
        if k > 0 {
            // the state across also touches the previous own state (a continuous line)
            w.adj.entry(o - 1).or_default().insert(e);
            w.adj.entry(e).or_default().insert(o - 1);
        }
        // provinces: own o*10+{0,1,2} (2 is the rear), enemy e*10+{0,1,2}
        for j in 0..3u32 {
            let (op, ep) = (o * 10 + j, e * 10 + j);
            let mut on = vec![(o * 10 + (j + 1) % 3, 0.0)];
            let mut en = vec![(e * 10 + (j + 1) % 3, 0.0)];
            if j < 2 {
                on.push((ep, if k % 3 == 0 { -0.3 } else { 0.0 }));
                en.push((op, if k % 3 == 0 { -0.3 } else { 0.0 }));
            }
            w.provs.insert(
                op,
                Prov {
                    id: op,
                    state: o,
                    terrain: "plains".into(),
                    neighbours: on,
                    coastal: j == 2 && k % 7 == 0,
                    ..Default::default()
                },
            );
            w.provs.insert(
                ep,
                Prov {
                    id: ep,
                    state: e,
                    terrain: if k % 4 == 0 {
                        "forest".into()
                    } else {
                        "plains".into()
                    },
                    neighbours: en,
                    forts: if k % 6 == 0 { 1.0 } else { 0.0 },
                    ..Default::default()
                },
            );
            w.state_provs.entry(o).or_default().push(op);
            w.state_provs.entry(e).or_default().push(ep);
        }
    }
    w.enemies.insert("E".into());
    w.hostile.insert("E".into());
    let n_armies = divisions.div_ceil(24).max(1);
    for a in 0..n_armies {
        let name = format!("A{a}");
        w.army_index.insert(name.clone(), a);
        w.armies.push(Army {
            name,
            group: Some(format!("G{}", a / 5)),
            commander: Some(format!("C{a}")),
            limit: 24,
            ..Default::default()
        });
    }
    for g in 0..n_armies.div_ceil(5) {
        w.groups.push(Group {
            name: format!("G{g}"),
            marshal: Some(format!("M{g}")),
            limit: 5,
            armies: (g * 5..(g * 5 + 5).min(n_armies))
                .map(|a| format!("A{a}"))
                .collect(),
            orders: Vec::new(),
        });
    }
    for i in 0..divisions {
        let a = i / 24;
        // armies hold neighbouring pieces of the line
        let o = 1 + ((i as u32 * pairs) / divisions.max(1) as u32).min(pairs - 1);
        let mut d = div(
            format!("d{i}"),
            Some(format!("A{a}")),
            o,
            o * 10 + (i as u32 % 3),
        );
        d.fast = i % 9 == 0;
        d.org = 0.4 + 0.6 * ((i * 37 % 100) as f64 / 100.0);
        d.supply = 0.5 + 0.5 * ((i * 53 % 100) as f64 / 100.0);
        d.in_combat = o % 4 == 0 && i % 3 == 0;
        w.div_index.insert(d.id.clone(), i);
        w.divs.push(d);
        w.armies[a].divs.push(i);
        *w.armies[a].states.entry(o).or_default() += 1;
    }
    w
}

/// The same line as hoi4 read bodies (armies, wars, supply rows, province graph), for the
/// picture -> world path.
pub fn line_picture(pairs: u32, divisions: usize, enemy_per_state: f64) -> Picture {
    line_picture_against(pairs, divisions, enemy_per_state, "E")
}

/// [`line_picture`] with the enemy read as `tag` (a game tag, which the tools' argument rules
/// take: a lane's whole hour through the emit guard needs one).
pub fn line_picture_against(
    pairs: u32,
    divisions: usize,
    enemy_per_state: f64,
    tag: &str,
) -> Picture {
    let w = line(pairs, divisions, enemy_per_state);
    let armies: Vec<Value> = w
        .armies
        .iter()
        .map(|a| {
            json!({"army": a.name, "army_group": a.group, "commander": a.commander, "division_limit": a.limit,
                   "divisions": a.divs.iter().map(|i| w.divs[*i].id.clone()).collect::<Vec<_>>(),
                   "plan": [], "states": a.states.iter().map(|(s, n)| (s.to_string(), json!(n))).collect::<serde_json::Map<_, _>>()})
        })
        .collect();
    let groups: Vec<Value> = w
        .groups
        .iter()
        .map(|g| json!({"army_group": g.name, "army_limit": g.limit, "field_marshal": g.marshal, "plan": []}))
        .collect();
    let mut held = Vec::new();
    for k in 0..pairs {
        let (o, e) = (1 + k, 1001 + k);
        let mut own = vec![o];
        if k + 1 < pairs {
            own.push(o + 1);
        }
        held.push(
            json!({"state_id": e, "controller": tag, "owner": tag, "name": format!("S{e}"),
                         "enemy_divisions": enemy_per_state, "adjacent_own_states": own}),
        );
    }
    let wars = json!({"wars": {"enemies": [tag], "wars": [{"enemy": {"tag": tag}}]},
                      "hostile_tags": [{"tag": tag}], "borders": [],
                      "enemy_held_adjacent_states": held, "threatened_own_states": [], "occupied_own_states": []});
    let rows: Vec<Value> = w
        .divs
        .iter()
        .map(|d| {
            json!({"id": d.id, "army": d.army, "state_id": d.state, "province_id": d.province,
                   "organisation_ratio": d.org, "hp_percent": d.strength, "supply_ratio": d.supply,
                   "in_combat": d.in_combat, "plan_order": 0,
                   "equipment": if d.fast { json!([{"archetype": "medium_tank_chassis", "have": 50.0}]) } else { json!([]) }})
        })
        .collect();
    let provinces: Vec<Value> = w
        .provs
        .values()
        .map(|p| {
            json!({"province": p.id, "state_id": p.state, "terrain": p.terrain, "coastal": p.coastal,
                   "neighbours": p.neighbours.iter().map(|n| n.0).collect::<Vec<_>>(),
                   "borders": p.neighbours.iter().map(|n| json!({"province": n.0, "river_attack_penalty": if n.1 == 0.0 { Value::Null } else { json!(n.1) }})).collect::<Vec<_>>(),
                   "forts_in_history": if p.forts > 0.0 { json!([{"level": p.forts}]) } else { json!([]) }})
        })
        .collect();
    Picture::from_bodies(
        1000,
        &[
            ("clock", json!({"player": PLAYER})),
            (
                "armies",
                json!({"armies": armies, "army_groups": groups, "unassigned": []}),
            ),
            ("wars", wars),
            ("battles", json!({"list": []})),
        ],
        &[
            ("hoi4_supply", json!({}), json!({"divisions": rows})),
            (
                "hoi4_province_graph",
                json!({"all": true}),
                json!({"provinces": provinces}),
            ),
        ],
    )
}
