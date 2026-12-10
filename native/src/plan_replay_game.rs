//! A RESPONSIVE REPLAY GAME (coordinator 9, 10 Dec; REVIEW-GATES-1210, the static replay): a
//! small game model behind the replay's fake tools. It applies what was ordered by simple stated
//! rules, so a gate reads the GAME after the ticks (where the divisions stand, who holds a state,
//! which armies exist, what the player was sent) and not the executor's own record.
//!
//! The rules (each a plain approximation of what the game does, stated so a gate knows what it
//! proves and what it does not). ADMISSION (coordinator 9, 10 Dec 12:26, F74): a rule is
//! admitted only with a live record that shows the game behaving so; the record is named after
//! each rule (W/c9/live/<run>, the file and its rows). A rule marked NO LIVE RECORD YET is the
//! model's assumption until a run shows it; the list of those is at the end.
//! - MOVE: a named move (or a whole-army move) sends the divisions to the target province (the
//!   order's `province_id`, else the target state's first province); they arrive after
//!   `hours_per_hop` per province border crossed on the shortest path (any path: no supply,
//!   terrain or enemy blocking).
//!   LIVE: zre1 game-actions plan-om-…-4/-5 (Army 1 1917 onto 9320, 2a54 onto 11331, Verified,
//!   divisions_heading 1) and day/d2_supply.json (both stand there at 1939.05.10.17, two
//!   moves 18 h earlier); zre1 plan-om-…-30 (1b20/1be4 onto 321, Verified) and
//!   day/d9_supply.json (moving_to 321 at 9496 20 h later). The travel time per border and
//!   arrival INTO an enemy-held province are NO LIVE RECORD YET (no strike division was read
//!   standing in 61 in round -zr).
//!   A moved division leaves its battle-plan order (plan_order 0, as the server reads it back).
//!   LIVE: zre1 issue_outcomes recalled_by_standing_order (plan_order_after {…: 0}).
//!   A division in combat is not moved (answered `not_moved`): NO LIVE RECORD YET.
//! - DETACH: the named divisions leave their army; `into` an existing army joins them to it,
//!   no `into` creates the next free "Army N" (answered `receipt.detail.joined`). An army left
//!   without divisions is gone from the roster.
//!   LIVE: zre1 plan-om-…-3 (Armee West Nord 4 -> joined "Army 1"), -21 (Armee Mitte 2 -> "Army
//!   2"), -29 (Army 2 into Army 1: joined "Army 1", source_gone true).
//!   A detach answered with no `joined` (`answer_joined` false): NO LIVE RECORD YET.
//! - FRONT / OFFENSIVE / EXECUTE: a front order lists all the army's divisions (their
//!   plan_order its id); the game refuses a front onto a state we control
//!   (`front_target_own`). An offensive needs the army's front (`plan_parent_unknown`). An
//!   executed offensive sends the front's divisions into its target state (a MOVE).
//!   NO LIVE RECORD YET in round -zr (zra: offensives refused army_has_no_front 18 times, the
//!   server's code for this case; the model answers plan_parent_unknown: F77 follows it).
//! - ASSIGN (`hoi4_army_plan {assign}`): the named divisions of the army take the army's order
//!   (`plan_order_unknown` when the army has no such order). LIVE: zre1 plan-om-…-31
//!   (Panzergruppe Nord assign onto order 14: NotApplied, moved 0, held_before 15: the game
//!   does NOT apply an assign of divisions already on the order: the model refuses it
//!   `action_not_applied` too).
//! - AREA DEFENCE: the order lists the army's divisions and walks those outside its states back
//!   in; and EACH GAME DAY it takes back every division of its army that left it (plan_order to
//!   the order, a MOVE back when outside its states), as the game does (the standing order that
//!   walked strikes back, F58 / D15b). LIVE: zre1 issue_outcomes H 60788932 / 60788939 / 60788957
//!   (Armee Pommern's 0f and 04, sent onto 3258/3340, walked back by order 67 each day).
//!   A standing FRONT of the recorded roster does the same over the states its divisions stand
//!   in at the read (F87). LIVE: zso1 issue_outcomes H+176 / H+195 (Armee Pommern's 0c and 04,
//!   sent onto 9388 and 3340 with unassign_first, walked back by its front order 66,
//!   armies_start.json: Pommern's only plan row is front 66); zso3 the same, ten recalls.
//! - A STATE FLIPS when the divisions of ours standing in it are at least `flip_ratio` times the
//!   enemy's for `flip_hours` (an empty state: any of ours for `flip_hours`), or by a scripted
//!   flip at its hour (`script`). A flipped state is ours with no enemy; a scripted loss sets
//!   the controller and the count. LIVE: zre1 (62 lost 1939.05.13.08, ours again 05.15.14 after 2
//!   of Army 2 struck it against 1.0 counted: issue_outcomes struck_on H 60788919); the ratio
//!   and the hours are NO LIVE RECORD YET (no battle was measured).
//! - EVENTS: an answer with a valid option closes the event; one for an event not open or an
//!   option it does not have is refused. LIVE: zre1 plan-om-…-13 (germany_mefo_bills.1, Verified,
//!   open false), -20 (news.22). The refusals: NO LIVE RECORD YET.
//! - RESEARCH, PRODUCTION, AFFAIRS (the C7, C8, C12 gates): slots, lines and political power as
//!   stated at their structs. A decision take the country cannot pay is not applied
//!   (`action_not_applied`): the g17c record cited at decisions_step (three refusals in nine
//!   days, then taken). The rest: NO LIVE RECORD YET.
//! - An order naming a division the game does not have is refused `unknown_division`: NO LIVE
//!   RECORD YET (zre3b: the save's missing divisions were refused army_unknown, F76).
//! - REACH (`hoi4_reach {state_id}`): per army, the divisions with a land route into the state
//!   over provinces of states we control (an enemy-held state is never crossed), `land_route`
//!   false when none. LIVE: w18b w23l3 day/w23l3_reach_61.json (Armee Nord land_route false, its
//!   path crossing POL-held provinces; the others true with all their division ids). Without it
//!   the executor fell back to the divisions standing beside the group, and a held group behind
//!   an own state was reached by no one (m4_a).
//! - Orders of other tools change nothing here (they are answered as the replay answers them).
//! - WAKES: the alarms in `gave_up` after each tick go through the run loop's own admission
//!   (`plan_run::deliver_wakes`); `delivered` holds what the player was sent.
//!
//! WHY THE GATES PASSED WHILE F74 FAILED LIVE: the model's MOVE rule matches the live record
//! (the staged divisions did reach their entries); no gate bed had a sequel struck on into a
//! state whose own strike still staged, so the executor never marked that staging attacked in
//! a gate. The gate f74_a_sequel_into_a_staging_target_does_not_cancel_its_attack is that bed.
//!
//! NO LIVE RECORD YET (the model's assumptions): travel hours per border; arrival into an
//! enemy-held province; a division in combat not moved; a detach answered with no name;
//! front_target_own and plan_parent_unknown; flip_ratio and flip_hours; event refusals;
//! research slots, production lines and their alert, political power gain; unknown_division.
//!
//! Not modelled: enemy movement, battles (casualties, organisation), supply, passage over
//! allied or accessed ground in the reach read, the air, the navy.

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

/// C7 (idle capacity): the research slots. A started technology runs `hours` game hours, then
/// is researched and its slot is empty; the hours each slot stood empty are counted.
#[derive(Clone, Debug, Default)]
pub(super) struct Research {
    /// per slot: the technology running and the hour it completes
    pub(super) slots: Vec<Option<(String, GameHour)>>,
    pub(super) researched: Vec<String>,
    /// the technologies startable once their prerequisites are done (here: always)
    pub(super) available: Vec<String>,
    pub(super) hours: GameHour,
    /// per slot, the game hours it stood empty
    pub(super) idle: Vec<GameHour>,
}

/// C8 (production): the military factories and their lines, and the equipment the fielded
/// divisions lack. The game's missing_equipment_production alert is lit while an equipment the
/// divisions lack has no line of its family; a line opened for it ends the shortfall's alert.
#[derive(Clone, Debug, Default)]
pub(super) struct Production {
    pub(super) military: i64,
    /// (equipment, factories)
    pub(super) lines: Vec<(String, i64)>,
    /// (archetype, short)
    pub(super) short: Vec<(String, f64)>,
}

impl Production {
    fn family(key: &str) -> &str {
        match key.rsplit_once('_') {
            Some((h, t)) if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) => h,
            _ => key,
        }
    }
    fn lines_of(&self, archetype: &str) -> usize {
        self.lines
            .iter()
            .filter(|(e, f)| *f > 0 && Self::family(e) == Self::family(archetype))
            .count()
    }
    /// The equipment the divisions lack that no line makes.
    pub(super) fn unmade(&self) -> Vec<String> {
        self.short
            .iter()
            .filter(|(a, n)| *n > 0.0 && self.lines_of(a) == 0)
            .map(|(a, _)| a.clone())
            .collect()
    }
}

/// C12 (affairs orders): political power gained daily and the decisions offered at a cost. A
/// take the country cannot pay does nothing in the game (the read-back finds it unchanged:
/// `action_not_applied`); one it can pay is taken, its cost paid, and it leaves the panel.
#[derive(Clone, Debug, Default)]
pub(super) struct Affairs {
    pub(super) power: f64,
    pub(super) per_day: f64,
    /// (decision, cost, whether the panel shows the cost)
    pub(super) offered: Vec<(String, f64, bool)>,
    /// the decisions the game took, with the hour
    pub(super) taken: Vec<(String, GameHour)>,
}

#[derive(Clone, Debug)]
pub(super) struct St {
    pub(super) owner: String,
    pub(super) controller: String,
    pub(super) enemy: f64,
    pub(super) provinces: Vec<i64>,
    superior_since: Option<GameHour>,
    /// since when an own state stands empty beside the enemy (`undefended_falls`)
    empty_since: Option<GameHour>,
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
    /// whether a detach answers the army the divisions joined (`receipt.detail.joined`)
    pub(super) answer_joined: bool,
    /// whether an own state left empty beside an enemy-held state with enemy counted is lost to
    /// it after `flip_hours` (off by default: the beds that test it turn it on)
    pub(super) undefended_falls: bool,
    /// the open events (the `hoi4_events` read's body): an event closes only when the game
    /// takes a valid answer (C11: never by the test)
    pub(super) events: Value,
    /// the answers the game took: (event, option as sent)
    pub(super) answered: Vec<(String, Value)>,
    /// the research model (None: the replay's recorded research reads)
    pub(super) research: Option<Research>,
    /// the production model (None: the replay's recorded production reads)
    pub(super) production: Option<Production>,
    /// the affairs model (None: the replay's recorded affairs reads)
    pub(super) affairs: Option<Affairs>,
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
        let events = last("hoi4_events");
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
        // the recorded division rows place their provinces too (a bed whose graph read covers
        // only some states: a division elsewhere read as state 0)
        for d in list(&supply, "divisions") {
            if let (Some(p), Some(st)) = (d["province_id"].as_i64(), d["state_id"].as_i64()) {
                if st > 0 && prov_state.get(&p).is_none_or(|x| *x == 0) {
                    prov_state.insert(p, st);
                }
            }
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
                    empty_since: None,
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
                })
                // a standing FRONT takes its army's divisions back onto its line the same way
                // (its line: the states its divisions stand in at the read)
                .or_else(|| {
                    let o = plan_rows.iter().find(|o| o["kind"] == json!("front"))?;
                    let name = text(&a["army"]);
                    let mut st: Vec<i64> = divisions
                        .values()
                        .filter(|d| d.army == name)
                        .map(|d| prov_state.get(&d.province).copied().unwrap_or(0))
                        .filter(|s| *s > 0)
                        .collect();
                    st.sort_unstable();
                    st.dedup();
                    if st.is_empty() {
                        st = a["main_state"].as_i64().into_iter().collect();
                    }
                    (!st.is_empty()).then(|| (o["id"].as_i64().unwrap_or(0), st))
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
            answer_joined: true,
            undefended_falls: false,
            events,
            answered: Vec::new(),
            research: None,
            production: None,
            affairs: None,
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

    /// The land hops from `from` into a province of `target` over provinces of states we
    /// control (the bridge's `hoi4_reach`: land adjacency and the controller read; an unread or
    /// hostile controller is never crossed). None: no land route.
    fn land_route(&self, from: i64, target: i64) -> Option<i64> {
        if self.state_of(from) == target {
            return Some(0);
        }
        let mut seen: HashMap<i64, i64> = HashMap::new();
        let mut q = VecDeque::new();
        seen.insert(from, 0);
        q.push_back(from);
        while let Some(p) = q.pop_front() {
            let n = seen[&p];
            for b in self.graph.get(&p).into_iter().flatten() {
                if seen.contains_key(b) {
                    continue;
                }
                let st = self.state_of(*b);
                if st == target {
                    return Some(n + 1);
                }
                if self.ours(st) {
                    seen.insert(*b, n + 1);
                    q.push_back(*b);
                }
            }
        }
        None
    }

    /// A province bordering `p` in the game's graph (the lowest id), if any.
    pub(super) fn neighbour(&self, p: i64) -> Option<i64> {
        self.graph.get(&p).and_then(|b| b.iter().min().copied())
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
            if let Some(r) = self.research.as_mut() {
                for (i, slot) in r.slots.iter_mut().enumerate() {
                    match slot.clone() {
                        Some((t, done)) if done <= at => {
                            r.researched.push(t);
                            *slot = None;
                        }
                        Some(_) => {}
                        None => r.idle[i] += step,
                    }
                }
            }
            if at % DAY == 0 {
                self.area_daily();
                if let Some(f) = self.affairs.as_mut() {
                    f.power += f.per_day;
                }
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
        if self.undefended_falls {
            self.fall_undefended();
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

    /// The rule `undefended_falls`: an own state none of ours stands in, beside a state the enemy
    /// holds with enemy counted, is lost to that enemy after `flip_hours` (one division of it
    /// crosses). LIVE zso2: 62 undefended from H+0 was lost on day 3.5 (postmortem "warned
    /// undefended since 1939.05.09.03"); 61, emptied by its temporary army's return at H+306,
    /// was lost again on day 18.8. The hours are NO LIVE RECORD YET (flip_hours).
    fn fall_undefended(&mut self) {
        let now = self.now;
        let ids: Vec<i64> = self.states.keys().copied().collect();
        for st in ids {
            if !self.ours(st) || self.states[&st].owner != self.tag {
                continue;
            }
            let beside: Option<(String, f64)> = self.states[&st]
                .provinces
                .iter()
                .flat_map(|p| self.graph.get(p).cloned().unwrap_or_default())
                .filter_map(|q| self.prov_state.get(&q).copied())
                .filter(|o| *o != st && !self.ours(*o))
                .filter_map(|o| {
                    let s = self.states.get(&o)?;
                    (s.enemy >= 1.0).then(|| (s.controller.clone(), s.enemy))
                })
                .max_by(|a, b| a.1.total_cmp(&b.1));
            let empty = self.standing_in(st).is_empty();
            let flip_hours = self.flip_hours;
            let s = self.states.get_mut(&st).expect("state");
            match (beside, empty, s.empty_since) {
                (Some(_), true, None) => s.empty_since = Some(now),
                (Some((by, _)), true, Some(t)) if now - t >= flip_hours => {
                    s.controller = by.clone();
                    s.enemy = 1.0;
                    s.empty_since = None;
                    self.flips.push((now, st, by));
                }
                (Some(_), true, Some(_)) => {}
                _ => s.empty_since = None,
            }
        }
    }

    /// Applies an order. None: the model has no rule for the tool (the replay answers it);
    /// Some(Err): the game refuses it; Some(Ok(detail)): applied, with the answer's detail.
    pub(super) fn apply(&mut self, name: &str, a: &Value) -> Option<Result<Value>> {
        if name == "hoi4_event_choose" {
            return Some(self.choose(a));
        }
        if name == "hoi4_decision_take" && self.affairs.is_some() {
            let now = self.now;
            let f = self.affairs.as_mut()?;
            let key = text(&a["decision"]).to_string();
            let Some(i) = f.offered.iter().position(|d| d.0 == key) else {
                return Some(Err(Error::new(
                    "decision_unavailable",
                    format!("{key} is not offered"),
                )));
            };
            if f.power + 1e-6 < f.offered[i].1 {
                return Some(Err(Error::new(
                    "action_not_applied",
                    format!(
                        "{key}: the decision did not change (political power {:.0})",
                        f.power
                    ),
                )));
            }
            f.power -= f.offered[i].1;
            f.offered.remove(i);
            f.taken.push((key.clone(), now));
            return Some(Ok(json!({"decision": key})));
        }
        if name == "hoi4_research_start" && self.research.is_some() {
            return Some(self.start_research(a));
        }
        if let Some(p) = self.production.as_mut() {
            let equipment = text(&a["equipment"]).to_string();
            let factories = a["factories"].as_i64().unwrap_or(1);
            let free = p.military - p.lines.iter().map(|l| l.1).sum::<i64>();
            match name {
                "hoi4_production_add" => {
                    if equipment.is_empty() || factories > free {
                        return Some(Err(Error::new(
                            "not_enough_factories",
                            format!("{free} military factories free, {factories} asked"),
                        )));
                    }
                    p.lines.push((equipment.clone(), factories));
                    return Some(Ok(json!({"line": p.lines.len() - 1})));
                }
                "hoi4_production_set" => {
                    let Some(i) = a["line"].as_u64().map(|i| i as usize) else {
                        return Some(Err(Error::new("invalid_arguments", "no line")));
                    };
                    let Some(have) = p.lines.get(i).map(|l| l.1) else {
                        return Some(Err(Error::new("line_unknown", format!("no line {i}"))));
                    };
                    if factories - have > free {
                        return Some(Err(Error::new(
                            "not_enough_factories",
                            format!("{free} military factories free"),
                        )));
                    }
                    p.lines[i].1 = factories;
                    return Some(Ok(json!({"line": i})));
                }
                _ => {}
            }
        }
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
        // a division the game no longer has (destroyed) is refused by name, as the bridge does
        let unknown: Vec<&String> = named
            .iter()
            .filter(|d| !self.divisions.contains_key(*d))
            .collect();
        if !unknown.is_empty() {
            return refuse("unknown_division", format!("no division {unknown:?}"));
        }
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
                Some(Ok(if self.answer_joined {
                    json!({"joined": into})
                } else {
                    json!({})
                }))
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
                // LIVE zre1 plan-om-…-31: an assign of divisions all already on the order moves
                // none in and is read back unchanged (NotApplied, moved 0, held_before 15)
                if !ids.is_empty()
                    && ids
                        .iter()
                        .all(|d| self.divisions.get(d).is_some_and(|x| x.plan_order == order))
                {
                    return refuse(
                        "action_not_applied",
                        format!("{army}: the divisions already hold order {order}; moved 0"),
                    );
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

    /// An event answer: the game takes an option the open event has (its index, or its key) and
    /// closes the event; an event not open, or an option it does not have, is refused.
    fn choose(&mut self, a: &Value) -> Result<Value> {
        let key = text(&a["event"]).to_string();
        let Some(i) = list(&self.events, "events")
            .iter()
            .position(|e| e["event"] == json!(key))
        else {
            return Err(Error::new("event_not_open", format!("no open event {key}")));
        };
        let row = self.events["events"][i].clone();
        let n = list(&row, "options").len();
        let valid = a["option"].as_u64().is_some_and(|o| (o as usize) < n)
            || a["option"]
                .as_str()
                .is_some_and(|o| strings(&row, "option_keys").iter().any(|k| k == o));
        if !valid {
            return Err(Error::new(
                "invalid_option",
                format!("{key} has no option {} ({n} options)", a["option"]),
            ));
        }
        if let Some(rows) = self.events["events"].as_array_mut() {
            rows.remove(i);
        }
        self.answered.push((key.clone(), a["option"].clone()));
        Ok(json!({"event": key, "closed": true}))
    }

    /// A research start: a technology available, not researched and not running goes into the
    /// slot named (else the first empty one); anything else is refused as the game's tree does.
    fn start_research(&mut self, a: &Value) -> Result<Value> {
        let now = self.now;
        let r = self.research.as_mut().expect("research model");
        let tech = text(&a["technology"]).to_string();
        let running = r.slots.iter().flatten().any(|(t, _)| *t == tech);
        if !r.available.contains(&tech) || r.researched.contains(&tech) || running {
            return Err(Error::new(
                "unavailable",
                format!("{tech} cannot be researched now"),
            ));
        }
        let slot = a["slot"]
            .as_u64()
            .map(|s| s as usize)
            .filter(|s| *s < r.slots.len())
            .or_else(|| r.slots.iter().position(Option::is_none));
        let Some(slot) = slot else {
            return Err(Error::new("no_free_slot", "every research slot runs"));
        };
        r.slots[slot] = Some((tech.clone(), now + r.hours));
        Ok(json!({"technology": tech, "slot": slot}))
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
            // LIVE: w18b w23l3 `hoi4_reach {state_id: 61}` (day/w23l3_reach_61.json): one row
            // per army, the divisions with a land route over own ground, `land_route` false and
            // no ids when none has one
            "hoi4_reach" if a["state_id"].is_i64() => {
                let target = a["state_id"].as_i64().unwrap_or(0);
                Some(json!({"own": self.tag, "states": [{"state_id": target,
                    "armies": self.armies.keys().map(|n| {
                        let ids = self.of_army(n);
                        let routes: Vec<(String, i64)> = ids.iter().filter_map(|id| {
                            let d = &self.divisions[id];
                            self.land_route(d.moving_to.unwrap_or(d.province), target)
                                .map(|h| (id.clone(), h))
                        }).collect();
                        let near = routes.iter().min_by_key(|(_, h)| *h);
                        json!({"army": n, "divisions": ids.len(),
                            "division_ids": routes.iter().map(|(i, _)| i.clone()).collect::<Vec<_>>(),
                            "reachable_count": routes.len(), "land_route": !routes.is_empty(),
                            "distance": near.map(|(_, h)| *h),
                            "nearest_division": near.map(|(i, _)| i.clone()), "unplaced": 0})
                    }).collect::<Vec<_>>()}]}))
            }
            "hoi4_events" if self.events.is_object() => Some(self.events.clone()),
            "hoi4_alerts" if self.production.is_some() => {
                let p = self.production.as_ref()?;
                let lit = !p.unmade().is_empty();
                Some(json!({"alerts": if lit {
                    json!([{"alert": "missing_equipment_production", "frame": 1}])
                } else {
                    json!([])
                }}))
            }
            "hoi4_stockpile" if self.production.is_some() => {
                let p = self.production.as_ref()?;
                Some(
                    json!({"equipment": p.short.iter().map(|(a, n)| json!({"archetype": a,
                    "fielded_short": n, "production_lines": p.lines_of(a)})).collect::<Vec<_>>()}),
                )
            }
            "hoi4_production_lines" if self.production.is_some() => {
                let p = self.production.as_ref()?;
                if a["offset"].as_u64().unwrap_or(0) > 0 {
                    return Some(json!({"lines": []}));
                }
                Some(
                    json!({"lines": p.lines.iter().enumerate().map(|(i, (e, f))| json!({
                    "line_kind": "military", "entry_index": i, "equipment_id": e,
                    "factory_counters": {"requested_factories_raw_signed": f},
                    "output": {"efficiency": 1.0}})).collect::<Vec<_>>()}),
                )
            }
            "hoi4_economy" if self.production.is_some() || self.affairs.is_some() => {
                let military = self.production.as_ref().map_or(0, |p| p.military);
                let power = self.affairs.as_ref().map_or(0.0, |f| f.power);
                Some(
                    json!({"factory_trigger_count": {"military": military, "civilian": 20},
                    "civilian_factories_available_for_projects": 0,
                    "political_power": {"raw_signed": (power * 100_000.0).round()}}),
                )
            }
            "hoi4_decisions_list" if self.affairs.is_some() => {
                let f = self.affairs.as_ref()?;
                Some(json!({"decisions": f.offered.iter().map(|(k, c, shown)| {
                    let mut row = json!({"decision": k, "title": k, "enabled": true,
                        "active_timer": false});
                    if *shown {
                        row["cost"] = json!(c);
                    }
                    row
                }).collect::<Vec<_>>()}))
            }
            "hoi4_research" if self.research.is_some() => {
                let r = self.research.as_ref()?;
                let slots: Vec<Value> = r
                    .slots
                    .iter()
                    .map(|s| json!({"researching": s.as_ref().map(|x| x.0.clone())}))
                    .collect();
                let researched: Vec<Value> =
                    r.researched.iter().map(|t| json!({"id": t})).collect();
                Some(json!({"slots": slots, "researched": researched}))
            }
            "hoi4_technology_list" if self.research.is_some() => {
                let r = self.research.as_ref()?;
                let open: Vec<&String> = r
                    .available
                    .iter()
                    .filter(|t| !r.researched.contains(*t))
                    .filter(|t| !r.slots.iter().flatten().any(|(x, _)| x == *t))
                    .collect();
                Some(json!({"available_only": true, "technologies": open}))
            }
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
                // the enemy counts follow the game: none on a state we control, the lost
                // states' count on their first province when the bed recorded none there
                let mut adjacent: Vec<Value> = list(&w, "enemy_held_adjacent_states")
                    .iter()
                    .filter(|r| r["state_id"].as_i64().is_none_or(|s| !self.ours(s)))
                    .cloned()
                    .collect();
                for (id, s) in &self.states {
                    if self.ours(*id)
                        || s.enemy <= 0.0
                        || adjacent.iter().any(|r| r["state_id"] == json!(id))
                    {
                        continue;
                    }
                    let mut own: Vec<i64> = s
                        .provinces
                        .iter()
                        .flat_map(|p| self.graph.get(p).cloned().unwrap_or_default())
                        .filter_map(|q| self.prov_state.get(&q).copied())
                        .filter(|o| o != id && self.ours(*o))
                        .collect();
                    own.sort_unstable();
                    own.dedup();
                    adjacent.push(json!({"state_id": id, "controller": s.controller,
                        "owner": s.owner, "enemy_divisions": s.enemy,
                        "adjacent_own_states": own}));
                }
                w["enemy_held_adjacent_states"] = json!(adjacent);
                if !w["enemy_divisions_by_province"].is_object() {
                    w["enemy_divisions_by_province"] = json!({});
                }
                if let Some(m) = w["enemy_divisions_by_province"].as_object_mut() {
                    m.retain(|k, _| k.parse::<i64>().map_or(true, |s| !self.ours(s)));
                    for (id, s) in &self.states {
                        if self.ours(*id) || s.enemy <= 0.0 || m.contains_key(&id.to_string()) {
                            continue;
                        }
                        if let Some(p) = s.provinces.first() {
                            m.insert(id.to_string(), json!({p.to_string(): s.enemy}));
                        }
                    }
                }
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
