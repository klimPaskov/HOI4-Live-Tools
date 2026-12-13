//! `hoi4_pockets`: enemy land cut off from its supply, judged from what the player sees: the controller of every land
//! province (the map's colours) and the supply hubs and naval bases standing on the map. No enemy supply value, area
//! or division state is read: those are hidden from the player (the game shows supply lines to its own side only).
//!
//! The game's rule (research-1210 POCKETS-AND-WEATHER A1-A3, 1.20.1; checked by seat H2 on 10 Dec as far as it is
//! used here): there is no "encircled" flag; a division is supplied while its province's connected land area of its
//! side reaches the capital's area or a supply node of its side (hub, or a naval base fed by sea). This tool computes
//! the visible analogue at province level:
//! 1. the provinces the named enemy side controls, joined over land contact (provinces.bmp) and the straits units
//!    walk (adjacencies.csv `sea` rows without a rule);
//! 2. a component is supplied when it holds a province of an enemy capital state (history files) or a province with
//!    a supply hub or a naval base standing (the game's building levels, as the map shows them);
//! 3. every other component is a pocket. A port counts as a source by default (the sea may be contested: said in
//!    `port_assumed_open`).
//!
//! Not known to the rule: access rights, allied supply through a third country. Stated in every answer.
use super::{mgmt, states, supplymem, wars};
use crate::error::{Error, Result};
use crate::platform::Process;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(super) const TOOL: &str = "hoi4_pockets";
/// Pockets larger than this are not listed province by province (a whole front cut off is a theatre, not a pocket).
const PROVINCES_LISTED: usize = 64;

/// Why a component is supplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Capital,
    Hub,
    Port,
}

/// The components of `held` over `edges` (pure), each with its first supply source by the order capital, hub, port.
pub(super) fn components(
    neighbours: &HashMap<i32, Vec<i32>>,
    held: &BTreeSet<i32>,
    source: &dyn Fn(i32) -> Option<Source>,
) -> Vec<(Vec<i32>, Option<Source>)> {
    let mut left = held.clone();
    let mut out = Vec::new();
    while let Some(&start) = left.iter().next() {
        left.remove(&start);
        let mut comp = vec![start];
        let mut i = 0;
        while i < comp.len() {
            for v in neighbours.get(&comp[i]).into_iter().flatten() {
                if left.remove(v) {
                    comp.push(*v);
                }
            }
            i += 1;
        }
        comp.sort_unstable();
        let mut best: Option<Source> = None;
        for p in &comp {
            if let Some(s) = source(*p) {
                let rank = |s: Source| match s {
                    Source::Capital => 0,
                    Source::Hub => 1,
                    Source::Port => 2,
                };
                if best.is_none_or(|b| rank(s) < rank(b)) {
                    best = Some(s);
                }
            }
        }
        out.push((comp, best));
    }
    out
}

/// The answer from the components (pure).
pub(super) fn answer(
    enemy: &[String],
    comps: &[(Vec<i32>, Option<Source>)],
    state_of: &dyn Fn(i32) -> Option<i32>,
    ports: &BTreeSet<i32>,
    seen: Option<&BTreeMap<i32, usize>>,
) -> Value {
    let mut pockets = Vec::new();
    let mut supplied = 0usize;
    let mut port_assumed = 0usize;
    for (comp, src) in comps {
        match src {
            Some(Source::Port) => {
                supplied += 1;
                port_assumed += 1;
            }
            Some(_) => supplied += 1,
            None => {
                let states: BTreeSet<i32> = comp.iter().filter_map(|p| state_of(*p)).collect();
                pockets.push(json!({"provinces": comp.len(),
                    "province_ids": (comp.len() <= PROVINCES_LISTED).then_some(comp),
                    "states": states,
                    "touches_port": comp.iter().any(|p| ports.contains(p)),
                    "seen_divisions": seen.map(|m| comp.iter().filter_map(|p| m.get(p)).sum::<usize>())}));
            }
        }
    }
    json!({"enemy_side": enemy, "pockets": pockets, "supplied_areas": supplied,
        "port_assumed_open": port_assumed,
        "rule": "enemy-controlled land joined over land contact and walkable straits; supplied when it holds an enemy capital-state province, a supply hub or a naval base (ports assumed open: the sea may be contested); every other area is a pocket",
        "unknown_to_the_rule": "access rights, allied supply through a third country, sea control behind a port",
        "seen_divisions": "enemy-side divisions the player's map shows inside each pocket (in or bordering a province we control; deeper ones are hidden, so the count is a floor); null when the divisions were not readable",
        "visibility": "public: province controllers and buildings as the map shows them, and the enemy divisions the map shows; no enemy supply value"})
}

pub(super) fn call(process: &dyn Process, args: &Map<String, Value>) -> Result<Value> {
    super::allowed(args, &["enemy"])?;
    let enemy: Vec<String> = args
        .get("enemy")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if enemy.is_empty()
        || enemy.len() > 32
        || enemy.iter().any(|t| {
            t.len() != 3
                || !t
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
    {
        return Err(Error::new(
            "invalid_arguments",
            "enemy: 1..32 country tags (the enemy side: the country and those fighting on its side)",
        ));
    }
    let dir = mgmt::game_dir(process)?;
    let mut neighbours: HashMap<i32, Vec<i32>> = wars::province_neighbours(&dir)?.as_ref().clone();
    let land: BTreeSet<i32> = neighbours.keys().copied().collect();
    if let Ok(adj) = std::fs::read_to_string(dir.join("map/adjacencies.csv")) {
        for (a, b) in wars::strait_edges(&adj, &land) {
            neighbours.entry(a).or_default().push(b);
            neighbours.entry(b).or_default().push(a);
        }
    }
    let state_of = wars::province_states(&dir)?;
    let capitals = super::front_plan::read_capitals(&dir);
    let capital_states: BTreeSet<i32> = enemy
        .iter()
        .filter_map(|t| capitals.get(t).copied())
        .collect();
    let (held, buildings, ours, places) = super::ui::read(process, |r, image| {
        let mut names: HashMap<i32, String> = HashMap::new();
        let mut held = BTreeSet::new();
        let mut ours = BTreeSet::new();
        let g = crate::game::layout(r);
        let gs = r.u64(image + g.gs_global)?;
        let player = r.i32(gs + g.player_tag)?;
        for p in &land {
            let Some(idx) = states::province_controller_id(r, image, *p)? else {
                continue;
            };
            if idx == player {
                ours.insert(*p);
            }
            if let std::collections::hash_map::Entry::Vacant(v) = names.entry(idx) {
                v.insert(states::tag_name(r, image, idx)?);
            }
            if enemy.contains(&names[&idx]) {
                held.insert(*p);
            }
        }
        // where the enemy side's divisions stand (only those the map shows are counted below)
        let places = (|| -> Result<Vec<i32>> {
            let w = super::diplomacy_state::world(r, image)?;
            let mut out = Vec::new();
            for tag in &enemy {
                let Ok(index) = super::diplomacy_state::tag_index_of(r, image, tag) else {
                    continue;
                };
                if let Some(&country) = w.country_of.get(&index) {
                    out.extend(
                        super::armies::division_places_of(r, image, country)?
                            .into_iter()
                            .map(|(_, _, p)| p),
                    );
                }
            }
            Ok(out)
        })()
        .ok();
        // the buildings standing on the enemy's land (public: the map draws them)
        let sys = supplymem::systems(r, image, gs)?;
        let mut buildings: BTreeMap<i32, (bool, u32)> = BTreeMap::new();
        for p in &held {
            if let Some(x) = supplymem::province_rail(r, image, &sys, *p)? {
                if x.supply_hub || x.naval_base_level > 0 {
                    buildings.insert(*p, (x.supply_hub, x.naval_base_level));
                }
            }
        }
        Ok((held, buildings, ours, places))
    })?;
    let seen: Option<BTreeMap<i32, usize>> = places.map(|ps| {
        let mut m = BTreeMap::new();
        for p in ps {
            if crate::visibility::enemy_division_seen(p, &|q| ours.contains(&q), &neighbours) {
                *m.entry(p).or_insert(0) += 1;
            }
        }
        m
    });
    let source = |p: i32| -> Option<Source> {
        if state_of.get(&p).is_some_and(|s| capital_states.contains(s)) {
            return Some(Source::Capital);
        }
        match buildings.get(&p) {
            Some((true, _)) => Some(Source::Hub),
            Some((false, n)) if *n > 0 => Some(Source::Port),
            _ => None,
        }
    };
    let comps = components(&neighbours, &held, &source);
    let ports: BTreeSet<i32> = buildings
        .iter()
        .filter(|(_, (_, n))| *n > 0)
        .map(|(p, _)| *p)
        .collect();
    Ok(answer(
        &enemy,
        &comps,
        &|p| state_of.get(&p).copied(),
        &ports,
        seen.as_ref(),
    ))
}

pub(super) fn tool() -> Value {
    json!({"name": TOOL, "description": "Read-only, no input: enemy land cut off from its supply, from what the player sees (province controllers and the supply hubs / naval bases standing on the map; no enemy supply or division data, which the game hides). `enemy`: the tags of the enemy side (the country and those fighting with it). The side's provinces are joined over land contact and walkable straits; an area is supplied when it holds a province of an enemy capital state, a supply hub or a naval base (ports are assumed open: `port_assumed_open` counts those areas); every other area is a pocket: provinces, province_ids (up to 64), states, touches_port, seen_divisions (the enemy divisions the map shows inside it, a floor: deeper ones are hidden). The game has no encircled flag, and enemy supply is hidden. Access rights and allied supply through third countries are not known to the rule.",
        "inputSchema": {"type": "object", "properties": {"enemy": {"type": "array", "items": {"type": "string", "minLength": 3, "maxLength": 3}, "minItems": 1, "maxItems": 32}}, "required": ["enemy"], "additionalProperties": false}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_cut_from_the_capital_is_a_pocket() {
        // a line 1-2-3-4-5; the enemy holds 1,2 (capital at 1) and 4,5 (no source); 3 is ours
        let mut n: HashMap<i32, Vec<i32>> = HashMap::new();
        for (a, b) in [(1, 2), (2, 3), (3, 4), (4, 5)] {
            n.entry(a).or_default().push(b);
            n.entry(b).or_default().push(a);
        }
        let held: BTreeSet<i32> = [1, 2, 4, 5].into_iter().collect();
        let src = |p: i32| (p == 1).then_some(Source::Capital);
        let c = components(&n, &held, &src);
        assert_eq!(
            c,
            vec![(vec![1, 2], Some(Source::Capital)), (vec![4, 5], None)]
        );
        let ports: BTreeSet<i32> = [5].into_iter().collect();
        let seen: BTreeMap<i32, usize> = [(4, 2), (2, 7)].into_iter().collect();
        let v = answer(&["SOV".into()], &c, &|p| Some(p * 10), &ports, Some(&seen));
        assert_eq!(v["pockets"][0]["seen_divisions"], 2);
        assert_eq!(v["pockets"][0]["provinces"], 2);
        assert_eq!(v["pockets"][0]["states"], json!([40, 50]));
        assert_eq!(v["pockets"][0]["touches_port"], true);
        assert_eq!(v["supplied_areas"], 1);
        // a hub inside makes it supplied; a port too, but said
        let src2 = |p: i32| match p {
            1 => Some(Source::Capital),
            5 => Some(Source::Port),
            _ => None,
        };
        let c2 = components(&n, &held, &src2);
        let v2 = answer(&["SOV".into()], &c2, &|_| None, &ports, None);
        assert_eq!(v2["pockets"], json!([]));
        assert_eq!(v2["port_assumed_open"], 1);
    }
}
