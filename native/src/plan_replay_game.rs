//! A RESPONSIVE REPLAY GAME (coordinator 9, 10 Dec; REVIEW-GATES-1210, the static replay): a
//! small game model behind the replay's fake tools. It applies what was ordered by simple stated
//! rules, so a gate reads the GAME after the ticks (where the divisions stand, who holds a state,
//! which armies exist, what the player was sent) and not the executor's own record.
//!
//! The rules (each a plain approximation of what the game does, stated so a gate knows what it
//! proves and what it does not):
//! - MOVE: a named move (or a whole-army move) sends the divisions to the target province (the
//!   order's `province_id`, else the target state's first province); they arrive after
//!   `hours_per_hop` per province border crossed on the shortest path (any path: no supply,
//!   terrain or enemy blocking). A moved division leaves its battle-plan order (plan_order 0,
//!   as the server reads it back). A division in combat is not moved (answered `not_moved`).
//! - DETACH: the named divisions leave their army; `into` an existing army joins them to it,
//!   no `into` creates the next free "Army N" (answered `receipt.detail.joined`). An army left
//!   without divisions is gone from the roster.
//! - FRONT / OFFENSIVE / EXECUTE: a front order lists all the army's divisions (their
//!   plan_order its id); the game refuses a front onto a state we control
//!   (`front_target_own`). An offensive needs the army's front (`plan_parent_unknown`). An
//!   executed offensive sends the front's divisions into its target state (a MOVE).
//! - ASSIGN (`hoi4_army_plan {assign}`): the named divisions of the army take the army's order
//!   (`plan_order_unknown` when the army has no such order).
//! - AREA DEFENCE: the order lists the army's divisions and walks those outside its states back
//!   in; and EACH GAME DAY it takes back every division of its army that left it (plan_order to
//!   the order, a MOVE back when outside its states), as the game does (the standing order that
//!   walked strikes back, F58 / D15b).
//! - A STATE FLIPS when the divisions of ours standing in it are at least `flip_ratio` times the
//!   enemy's for `flip_hours` (an empty state: any of ours for `flip_hours`), or by a scripted
//!   flip at its hour (`script`). A flipped state is ours with no enemy; a scripted loss sets
//!   the controller and the count.
//! - Orders of other tools change nothing here (they are answered as the replay answers them).
//! - WAKES: the alarms in `gave_up` after each tick go through the run loop's own admission
//!   (`plan_run::deliver_wakes`); `delivered` holds what the player was sent.
//!
//! Not modelled: enemy movement, battles (casualties, organisation), supply, reach reads
//! (`hoi4_reach` stays the recorded one), the air, the navy.

use super::plan_replay::ReplayTools;
use super::*;
use std::collections::{BTreeMap, HashMap, VecDeque};

#[derive(Clone, Debug)]
pub(super) struct Div {
    pub(super) army: String,
    pub(super) province: i64,
    pub(super) moving_to: Option<i64>,
    pub(super) arrive: GameHour,
    pub(super) plan_order: i64,
    pub(super) in_combat: bool,
    /// the recorded row (fields the model does not change ride along)
    row: Value,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Army {
    /// the recorded row (commander, limits, ...)
    row: Value,
    /// battle-plan orders, in the read's shape
    pub(super) plan: Vec<Value>,
    /// the area defence: (order id, its states)
    pub(super) area: Option<(i64, Vec<i64>)>,
}

#[derive(Clone, Debug)]
pub(super) struct St {
    pub(super) owner: String,
    pub(super) controller: String,
    pub(super) enemy: f64,
    pub(super) provinces: Vec<i64>,
    superior_since: Option<GameHour>,
    row: Value,
}

#[derive(Clone, Debug)]
pub(super) struct Game {
    pub(super) tag: String,
    pub(super) now: GameHour,
    pub(super) divisions: BTreeMap<String, Div>,
    pub(super) armies: BTreeMap<String, Army>,
    pub(super) states: BTreeMap<i64, St>,
    prov_state: HashMap<i64, i64>,
    graph: HashMap<i64, Vec<i64>>,
    /// scripted controller changes: (hour, state, controller, enemy divisions)
    pub(super) script: Vec<(GameHour, i64, String, f64)>,
    pub(super) hours_per_hop: GameHour,
    pub(super) flip_ratio: f64,
    pub(super) flip_hours: GameHour,
    next_order: i64,
    /// what the player was sent (the run loop's admission of `gave_up`)
    pub(super) delivered: Vec<Value>,
    /// the hours flips happened: (hour, state, controller)
    pub(super) flips: Vec<(GameHour, i64, String)>,
    wars: Value,
}

impl Game {
    /// The game as the replay's reads stand now (`armies`, `supply {summary:false}`, `wars`,
    /// `states`, the province graph).
    pub(super) fn from_reads(tools: &ReplayTools, plan: &Value, now: GameHour) -> Game {
        let last = |tool: &str| {
            tools
                .reads
                .iter()
                .rev()
                .find(|(t, a, _)| {
                    t == tool && (tool != "hoi4_supply" || a["summary"] == json!(false))
                })
                .map(|(_, _, b)| b.clone())
                .unwrap_or(Value::Null)
        };
        let roster = last("hoi4_armies");
        let supply = last("hoi4_supply");
        let wars = last("hoi4_wars");
        let graph_read = last("hoi4_province_graph");
        let mut prov_state = HashMap::new();
        let mut graph: HashMap<i64, Vec<i64>> = HashMap::new();
        for p in list(&graph_read, "provinces") {
            let id = p["province"].as_i64().unwrap_or(0);
            prov_state.insert(id, p["state_id"].as_i64().unwrap_or(0));
            graph.insert(
                id,
                list(p, "borders")
                    .iter()
                    .filter_map(|b| b["province"].as_i64())
                    .collect(),
            );
        }
        let mut states = BTreeMap::new();
        for r in list(&tools.states, "states") {
            let id = r["state_id"].as_i64().unwrap_or(0);
            let provinces: Vec<i64> = list(r, "provinces")
                .iter()
                .filter_map(|p| p["province"].as_i64())
                .collect();
            for p in &provinces {
                prov_state.entry(*p).or_insert(id);
            }
            let enemy = list(&wars, "occupied_own_states")
                .iter()
                .find(|o| o["state_id"] == json!(id))
                .and_then(|o| o["enemy_divisions"].as_f64())
                .unwrap_or(0.0);
            states.insert(
                id,
                St {
                    owner: text(&r["owner"]).to_string(),
                    controller: text(&r["controller"]).to_string(),
                    enemy,
                    provinces,
                    superior_since: None,
                    row: r.clone(),
                },
            );
        }
        // the war read is the truth of who holds our states at this moment
        for o in list(&wars, "occupied_own_states") {
            if let Some(s) = o["state_id"].as_i64().and_then(|i| states.get_mut(&i)) {
                s.controller = text(&o["controller"]).to_string();
            }
        }
        let mut divisions = BTreeMap::new();
        for d in list(&supply, "divisions") {
            divisions.insert(
                text(&d["id"]).to_string(),
                Div {
                    army: text(&d["army"]).to_string(),
                    province: d["province_id"].as_i64().unwrap_or(0),
                    moving_to: d["moving_to"].as_i64(),
                    arrive: now,
                    plan_order: d["plan_order"].as_i64().unwrap_or(0),
                    in_combat: d["in_combat"] == json!(true),
                    row: d.clone(),
                },
            );
        }
        let mut armies = BTreeMap::new();
        let mut next_order = 100;
        for a in list(&roster, "armies") {
            let plan_rows: Vec<Value> = list(a, "plan").to_vec();
            for o in &plan_rows {
                next_order = next_order.max(o["id"].as_i64().unwrap_or(0) + 1);
                for x in list(o, "offensives") {
                    next_order = next_order.max(x["id"].as_i64().unwrap_or(0) + 1);
                }
            }
            let area = plan_rows
                .iter()
                .find(|o| o["kind"] == json!("area_defense"))
                .map(|o| {
                    let mut st: Vec<i64> = o["states"]
                        .as_array()
                        .map(|s| s.iter().filter_map(Value::as_i64).collect())
                        .unwrap_or_default();
                    if st.is_empty() {
                        st = a["main_state"].as_i64().into_iter().collect();
                    }
                    (o["id"].as_i64().unwrap_or(0), st)
                });
            armies.insert(
                text(&a["army"]).to_string(),
                Army {
                    row: a.clone(),
                    plan: plan_rows,
                    area,
                },
            );
        }
        let obliged = &plan["obliged"];
        Game {
            tag: tools.tag.clone(),
            now,
            divisions,
            armies,
            states,
            prov_state,
            graph,
            script: Vec::new(),
            hours_per_hop: 12,
            flip_ratio: obliged["attack_ratio"].as_f64().unwrap_or(2.0),
            flip_hours: 48,
            next_order,
            delivered: Vec::new(),
            flips: Vec::new(),
            wars,
        }
    }

    /// The state a province lies in.
    pub(super) fn state_of(&self, province: i64) -> i64 {
        self.prov_state.get(&province).copied().unwrap_or(0)
    }

    /// The divisions of ours standing (arrived) in `state`.
    pub(super) fn standing_in(&self, state: i64) -> Vec<String> {
        self.divisions
            .iter()
            .filter(|(_, d)| d.moving_to.is_none() && self.state_of(d.province) == state)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The divisions of `army`.
    pub(super) fn of_army(&self, army: &str) -> Vec<String> {
        self.divisions
            .iter()
            .filter(|(_, d)| d.army == army)
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Whether we control `state`.
    pub(super) fn ours(&self, state: i64) -> bool {
        self.states
            .get(&state)
            .is_some_and(|s| s.controller == self.tag)
    }

    /// Scripts a controller change of `state` at `hour` (`enemy` divisions in it).
    #[allow(dead_code)] // (the scripted-loss gates come next)
    pub(super) fn flip_at(&mut self, hour: GameHour, state: i64, controller: &str, enemy: f64) {
        self.script
            .push((hour, state, controller.to_string(), enemy));
    }

    fn hops(&self, from: i64, to: i64) -> Option<GameHour> {
        if from == to {
            return Some(0);
        }
        let mut seen: HashMap<i64, GameHour> = HashMap::new();
        let mut q = VecDeque::new();
        seen.insert(from, 0);
        q.push_back(from);
        while let Some(p) = q.pop_front() {
            let n = seen[&p];
            for b in self.graph.get(&p).into_iter().flatten() {
                if !seen.contains_key(b) {
                    if *b == to {
                        return Some(n + 1);
                    }
                    seen.insert(*b, n + 1);
                    q.push_back(*b);
                }
            }
        }
        None
    }

    fn send(&mut self, id: &str, to: i64) {
        let hops = self
            .divisions
            .get(id)
            .and_then(|d| self.hops(d.province, to))
            .unwrap_or(1);
        let arrive = self.now + hops * self.hours_per_hop;
        if let Some(d) = self.divisions.get_mut(id) {
            if d.province == to {
                d.moving_to = None;
            } else {
                d.moving_to = Some(to);
                d.arrive = arrive;
            }
        }
    }

    fn first_province(&self, state: i64) -> Option<i64> {
        self.states
            .get(&state)
            .and_then(|s| s.provinces.first().copied())
    }

    fn order_id(&mut self) -> i64 {
        self.next_order += 1;
        self.next_order
    }

    /// Takes the game to `now`: arrivals, the area defences' daily take-back, flips.
    pub(super) fn advance(&mut self, now: GameHour) {
        if now <= self.now {
            self.now = self.now.max(now);
            return;
        }
        let mut at = self.now;
        while at < now {
            let step = (now - at).min(1);
            at += step;
            self.now = at;
            for d in self.divisions.values_mut() {
                if let Some(to) = d.moving_to {
                    if d.arrive <= at {
                        d.province = to;
                        d.moving_to = None;
                    }
                }
            }
            if at % DAY == 0 {
                self.area_daily();
            }
            self.flip_states();
        }
    }

    fn area_daily(&mut self) {
        let areas: Vec<(String, i64, Vec<i64>)> = self
            .armies
            .iter()
            .filter_map(|(n, a)| a.area.clone().map(|(o, s)| (n.clone(), o, s)))
            .collect();
        for (army, order, area) in areas {
            for id in self.of_army(&army) {
                let (left, outside) = {
                    let d = &self.divisions[&id];
                    let at = self.state_of(d.moving_to.unwrap_or(d.province));
                    (d.plan_order != order, !area.contains(&at))
                };
                if !left {
                    continue;
                }
                if let Some(d) = self.divisions.get_mut(&id) {
                    d.plan_order = order;
                }
                if outside {
                    if let Some(p) = area.first().and_then(|s| self.first_province(*s)) {
                        self.send(&id, p);
                    }
                }
            }
        }
    }

    fn flip_states(&mut self) {
        let now = self.now;
        let script: Vec<(GameHour, i64, String, f64)> =
            self.script.iter().filter(|s| s.0 <= now).cloned().collect();
        self.script.retain(|s| s.0 > now);
        for (_, st, by, n) in script {
            if let Some(s) = self.states.get_mut(&st) {
                s.controller = by.clone();
                s.enemy = n;
                s.superior_since = None;
            }
            self.flips.push((now, st, by));
        }
        let ids: Vec<i64> = self.states.keys().copied().collect();
        for st in ids {
            if self.ours(st) {
                continue;
            }
            let ours = self.standing_in(st).len() as f64;
            let s = &self.states[&st];
            let superior = ours > 0.0 && ours >= self.flip_ratio * s.enemy;
            let since = s.superior_since;
            let tag = self.tag.clone();
            let flip_hours = self.flip_hours;
            let s = self.states.get_mut(&st).expect("state");
            match (superior, since) {
                (false, _) => s.superior_since = None,
                (true, None) => s.superior_since = Some(now),
                (true, Some(t)) if now - t >= flip_hours => {
                    s.controller = tag.clone();
                    s.enemy = 0.0;
                    s.superior_since = None;
                    self.flips.push((now, st, tag));
                }
                _ => {}
            }
        }
        for d in self.divisions.values_mut() {
            let st = self.prov_state.get(&d.province).copied().unwrap_or(0);
            d.in_combat = d.moving_to.is_none()
                && self
                    .states
                    .get(&st)
                    .is_some_and(|s| s.controller != self.tag && s.enemy > 0.0);
        }
    }

    /// Applies an order. None: the model has no rule for the tool (the replay answers it);
    /// Some(Err): the game refuses it; Some(Ok(detail)): applied, with the answer's detail.
    pub(super) fn apply(&mut self, name: &str, a: &Value) -> Option<Result<Value>> {
        let army = text(&a["army"]).to_string();
        let known = self.armies.contains_key(&army);
        let refuse = |code: &'static str, msg: String| Some(Err(Error::new(code, msg)));
        match name {
            "hoi4_army_move"
            | "hoi4_army_detach"
            | "hoi4_army_front"
            | "hoi4_army_offensive"
            | "hoi4_army_plan"
            | "hoi4_army_area_defense"
                if !known =>
            {
                return refuse("army_not_found", format!("no army {army}"));
            }
            _ => {}
        }
        let named: Vec<String> = strings(a, "divisions");
        let own = self.of_army(&army);
        let foreign: Vec<&String> = named.iter().filter(|d| !own.contains(d)).collect();
        match name {
            "hoi4_army_move" => {
                if !foreign.is_empty() {
                    return refuse(
                        "not_applied",
                        format!("divisions not in {army}: {foreign:?}"),
                    );
                }
                let target = a["province_id"]
                    .as_i64()
                    .or_else(|| a["state_id"].as_i64().and_then(|s| self.first_province(s)))?;
                let ids = if named.is_empty() { own } else { named };
                let mut taken = Vec::new();
                let mut not_moved = Vec::new();
                for id in &ids {
                    if self.divisions[id].in_combat {
                        not_moved.push(id.clone());
                        continue;
                    }
                    self.send(id, target);
                    if let Some(d) = self.divisions.get_mut(id) {
                        d.plan_order = 0;
                    }
                    taken.push(id.clone());
                }
                if a["divisions"].is_null() {
                    if let Some(x) = self.armies.get_mut(&army) {
                        x.plan.clear();
                        x.area = None;
                    }
                }
                if taken.is_empty() {
                    return refuse(
                        "not_applied",
                        format!("no division moved: in combat {not_moved:?}"),
                    );
                }
                Some(Ok(json!({"taken": taken, "not_moved": not_moved})))
            }
            "hoi4_army_detach" => {
                if named.is_empty() || !foreign.is_empty() {
                    return refuse(
                        "not_applied",
                        format!("divisions not in {army}: {foreign:?}"),
                    );
                }
                let into = match a["into"].as_str() {
                    Some(i) if self.armies.contains_key(i) => i.to_string(),
                    Some(i) => return refuse("army_not_found", format!("no army {i}")),
                    None => {
                        let mut n = 1;
                        while self.armies.contains_key(&format!("Army {n}")) {
                            n += 1;
                        }
                        let name = format!("Army {n}");
                        let mut row = self.armies[&army].row.clone();
                        row["army"] = json!(name);
                        row["commander"] = Value::Null;
                        self.armies.insert(
                            name.clone(),
                            Army {
                                row,
                                plan: Vec::new(),
                                area: None,
                            },
                        );
                        name
                    }
                };
                for id in &named {
                    if let Some(d) = self.divisions.get_mut(id) {
                        d.army = into.clone();
                        d.plan_order = 0;
                    }
                }
                if self.of_army(&army).is_empty() {
                    self.armies.remove(&army);
                }
                Some(Ok(json!({"joined": into})))
            }
            "hoi4_army_front" => {
                let st = a["state_id"].as_i64().unwrap_or(0);
                if self.ours(st) {
                    return refuse("front_target_own", format!("state {st} is ours"));
                }
                let id = self.order_id();
                for d in &own {
                    if let Some(x) = self.divisions.get_mut(d) {
                        x.plan_order = id;
                    }
                }
                let x = self.armies.get_mut(&army)?;
                x.plan.retain(|o| o["kind"] != json!("front"));
                x.area = None;
                x.plan.retain(|o| o["kind"] != json!("area_defense"));
                x.plan.push(json!({"id": id, "kind": "front", "executing": false,
                    "state_id": st, "offensives": [], "division_ids": own, "divisions": own.len()}));
                Some(Ok(json!({"order": id})))
            }
            "hoi4_army_offensive" => {
                let st = a["state_id"].as_i64().unwrap_or(0);
                let id = self.order_id();
                let x = self.armies.get_mut(&army)?;
                let Some(front) = x.plan.iter_mut().find(|o| o["kind"] == json!("front")) else {
                    return refuse("plan_parent_unknown", format!("{army} has no front"));
                };
                if let Some(offs) = front["offensives"].as_array_mut() {
                    offs.push(json!({"id": id, "executing": false, "state_id": st}));
                }
                Some(Ok(json!({"order": id})))
            }
            "hoi4_army_plan" if a["execute"] == json!(true) => {
                let mut go: Vec<(Vec<String>, i64)> = Vec::new();
                if let Some(x) = self.armies.get_mut(&army) {
                    for o in x.plan.iter_mut() {
                        let ids = strings(o, "division_ids");
                        for off in o["offensives"].as_array_mut().into_iter().flatten() {
                            off["executing"] = json!(true);
                            if let Some(st) = off["state_id"].as_i64() {
                                go.push((ids.clone(), st));
                            }
                        }
                    }
                }
                for (ids, st) in go {
                    if let Some(p) = self.first_province(st) {
                        let mine: Vec<String> = ids
                            .iter()
                            .filter(|i| self.divisions.get(*i).is_some_and(|d| d.army == army))
                            .cloned()
                            .collect();
                        for id in &mine {
                            self.send(id, p);
                        }
                    }
                }
                Some(Ok(json!({})))
            }
            "hoi4_army_plan" if a["assign"].is_object() => {
                let order = a["assign"]["order"].as_i64().unwrap_or(0);
                let ids = strings(&a["assign"], "divisions");
                let has = self.armies.get(&army).is_some_and(|x| {
                    x.plan.iter().any(|o| {
                        o["id"] == json!(order)
                            || list(o, "offensives")
                                .iter()
                                .any(|f| f["id"] == json!(order))
                    })
                });
                if !has {
                    return refuse("plan_order_unknown", format!("{army} has no order {order}"));
                }
                if ids.iter().any(|d| !own.contains(d)) {
                    return refuse("not_applied", format!("divisions not in {army}"));
                }
                for id in &ids {
                    if let Some(d) = self.divisions.get_mut(id) {
                        d.plan_order = order;
                    }
                }
                Some(Ok(json!({"assigned": ids})))
            }
            "hoi4_army_area_defense" => {
                let area: Vec<i64> = a["states"]
                    .as_array()
                    .map(|s| s.iter().filter_map(Value::as_i64).collect())
                    .unwrap_or_default();
                let id = self.order_id();
                for d in &own {
                    if let Some(x) = self.divisions.get_mut(d) {
                        x.plan_order = id;
                    }
                }
                let back = area.first().and_then(|s| self.first_province(*s));
                for d in &own {
                    let at = self.state_of(self.divisions[d].province);
                    if !area.contains(&at) {
                        if let Some(p) = back {
                            self.send(d, p);
                        }
                    }
                }
                let x = self.armies.get_mut(&army)?;
                x.plan.clear();
                x.plan.push(json!({"id": id, "kind": "area_defense", "executing": false,
                    "states": area, "offensives": [], "division_ids": own, "divisions": own.len()}));
                x.area = Some((id, area));
                Some(Ok(json!({"order": id})))
            }
            _ => None,
        }
    }

    /// The game's answer to a read it models; None: the replay's recorded answer.
    pub(super) fn read(&self, name: &str, a: &Value) -> Option<Value> {
        match name {
            "hoi4_armies" => Some(json!({"armies": self.armies.iter().map(|(n, x)| {
                let ids = self.of_army(n);
                let mut by: BTreeMap<String, usize> = BTreeMap::new();
                for id in &ids {
                    let d = &self.divisions[id];
                    *by.entry(self.state_of(d.province).to_string()).or_default() += 1;
                }
                let main = by.iter().max_by_key(|(_, c)| **c).and_then(|(s, _)| s.parse::<i64>().ok());
                let plan: Vec<Value> = x.plan.iter().map(|o| {
                    let mut o = o.clone();
                    let mine: Vec<&String> = ids.iter()
                        .filter(|i| self.divisions[*i].plan_order == o["id"].as_i64().unwrap_or(-1))
                        .collect();
                    o["division_ids"] = json!(mine);
                    o["divisions"] = json!(mine.len());
                    o
                }).collect();
                let mut row = x.row.clone();
                row["army"] = json!(n);
                row["divisions"] = json!(ids);
                row["division_ids"] = json!(ids);
                row["division_count"] = json!(ids.len());
                row["main_state"] = json!(main);
                row["states"] = json!(by);
                row["battle_plan_orders"] = json!(plan.len());
                row["executing"] = json!(plan.iter().any(|o| list(o, "offensives").iter().any(|f| f["executing"] == json!(true))));
                row["plan"] = json!(plan);
                row
            }).collect::<Vec<_>>(), "army_groups": [], "unassigned": [], "unassigned_by_state": []})),
            "hoi4_supply" if a["summary"] == json!(false) => Some(json!({"divisions":
                self.divisions.iter().map(|(id, d)| {
                    let mut r = d.row.clone();
                    r["id"] = json!(id);
                    r["army"] = json!(d.army);
                    r["province_id"] = json!(d.province);
                    r["state_id"] = json!(self.state_of(d.province));
                    r["moving_to"] = json!(d.moving_to);
                    r["in_combat"] = json!(d.in_combat);
                    r["plan_order"] = json!(d.plan_order);
                    r
                }).collect::<Vec<_>>()})),
            "hoi4_wars" if a.get("enemies").is_none() => {
                let mut w = self.wars.clone();
                w["occupied_own_states"] = json!(self
                    .states
                    .iter()
                    .filter(|(_, s)| s.owner == self.tag && s.controller != self.tag)
                    .map(|(id, s)| json!({"state_id": id, "controller": s.controller,
                        "enemy_divisions": s.enemy, "own_divisions": self.standing_in(*id).len(),
                        "name": s.row["name"]}))
                    .collect::<Vec<_>>());
                Some(w)
            }
            _ => None,
        }
    }

    /// The `hoi4_states` rows with the game's controllers.
    pub(super) fn states_rows(&self, rows: &Value) -> Value {
        let mut rows = rows.clone();
        for r in rows["states"].as_array_mut().into_iter().flatten() {
            if let Some(s) = r["state_id"].as_i64().and_then(|i| self.states.get(&i)) {
                r["controller"] = json!(s.controller);
                for p in r["provinces"].as_array_mut().into_iter().flatten() {
                    p["controller"] = json!(s.controller);
                }
            }
        }
        rows
    }
}
