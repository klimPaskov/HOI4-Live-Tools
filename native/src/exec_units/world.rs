//! The typed view of one picture: armies, divisions, states, borders, battles and map facts, read
//! once per game hour from the section bodies (each body is exactly the named
//! read tool's answer) and the declared extra reads. Every field the game did not give stays
//! `None` or is marked unread; nothing is guessed silently.
//!
//! Sources (body -> fields):
//! - `armies` (hoi4_armies): armies with group, commander, limit, division ids, plan orders,
//!   states; army groups with field marshal and army limit; unassigned divisions.
//! - extra `hoi4_supply {}` (division rows) or `hoi4_army_state {}` (module rows): per division
//!   province, state, organisation, strength, supply, heading, plan order, combat.
//! - `wars` (hoi4_wars): enemies, hostile tags, borders per neighbour, enemy-held adjacent
//!   states and threatened own states with `enemy_divisions` (what the player's map shows),
//!   occupied own states.
//! - `battles` (hoi4_battles): our battles with both sides' engaged divisions.
//! - extra `hoi4_province_graph {...}` (once per run, map files): terrain, neighbours, rivers,
//!   forts, coast per province.
//! - extra `hoi4_weather {...}`, `hoi4_air_regions {}` / plan rows: weather and air per state.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{json, Value};

use super::core_draft::{GameHour, Picture};

pub type StateId = u32;
pub type ProvId = u32;

/// A division's role, from its template's statistics (or, without them, its held equipment). One
/// source for every decision that asks what a division is for: the armour axis masses `Armour` and
/// `Motorised`, attacks never take `Security`, and `Unknown` (no fact read) is named in the
/// `template_unclassified` fault row and counts as no fast division.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    /// hard and fast: tracked armour (hardness at least `units.mobile.hardness_min`, mobile)
    Armour,
    /// fast, not hard: motorised or mechanised infantry, fast cavalry-like templates
    Motorised,
    /// the line: foot infantry and templates like it
    Line,
    /// far weaker in attack per width than the line, not fast: security and garrison templates
    /// (hold ground behind the front, never attack)
    Security,
    /// no statistic and no equipment read for its template
    #[default]
    Unknown,
}

impl Role {
    pub fn fast(self) -> bool {
        matches!(self, Role::Armour | Role::Motorised)
    }
    /// whether the division may be given an attack
    pub fn attacks(self) -> bool {
        !matches!(self, Role::Security)
    }
    pub fn name(self) -> &'static str {
        match self {
            Role::Armour => "armour",
            Role::Motorised => "motorised",
            Role::Line => "line",
            Role::Security => "security",
            Role::Unknown => "unknown",
        }
    }
}

/// One own division.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Div {
    pub id: String,
    pub army: Option<String>,
    pub province: Option<ProvId>,
    pub state: Option<StateId>,
    /// organisation as a share of its maximum (0..1, above 1 with bonuses)
    pub org: f64,
    /// strength (hit points) as a share of the template's maximum
    pub strength: f64,
    /// supply status 0..1 (1 = fully supplied)
    pub supply: f64,
    /// supply need a day when read (the weight of its supply in an army's mean), else None
    pub supply_need: Option<f64>,
    /// the supply above was read (false: the default 1.0 stands, UNKNOWN to a decision)
    pub supply_read: bool,
    pub in_combat: bool,
    /// the province it marches on, None when standing
    pub heading: Option<ProvId>,
    /// the battle-plan order holding it: Some(0) none, None unread
    pub plan_order: Option<i64>,
    pub template: Option<String>,
    /// a fast division (armour, motorised, mechanised): `role.fast()`
    pub fast: bool,
    /// what the division is for (see [`Role`]); `Unknown` when its template has no fact
    pub role: Role,
    /// true when the row came from a per-division read (else defaults)
    pub read: bool,
}

/// One battle-plan order of an army or army group.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanOrder {
    pub id: i64,
    pub kind: String,
    pub divisions: u32,
    pub executing: bool,
    pub states: Vec<StateId>,
    pub provinces: Vec<ProvId>,
    pub children: Vec<PlanOrder>,
    /// the divisions the order carries (the read's `division_ids`)
    pub division_ids: Vec<String>,
    /// a front: its divisions standing on the line (the read's `line.divisions_on_line`)
    pub on_line: Option<u32>,
    /// an offensive: the provinces of its target line (1 = the one-province kind)
    pub target_provinces: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Army {
    pub name: String,
    pub group: Option<String>,
    pub commander: Option<String>,
    /// the commander's division limit (the game's, read)
    pub limit: u32,
    pub divs: Vec<usize>,
    pub orders: Vec<PlanOrder>,
    pub executing: bool,
    pub main_state: Option<StateId>,
    pub states: BTreeMap<StateId, u32>,
    /// mean planning bonus of its divisions (0..), when read
    pub planning: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub name: String,
    pub marshal: Option<String>,
    pub limit: u32,
    pub armies: Vec<String>,
    pub orders: Vec<PlanOrder>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StateInfo {
    pub id: StateId,
    pub name: String,
    pub owner: Option<String>,
    pub controller: Option<String>,
    /// enemy divisions the player's map shows there (None = not read)
    pub enemy_divs: Option<f64>,
    pub vp: f64,
    /// the state's victory-point provinces as the states read gives them: (controller, points)
    pub vp_rows: Vec<(Option<String>, f64, Option<ProvId>)>,
}

impl StateInfo {
    /// The victory points of the state not yet controlled by `us` (the provinces' controllers
    /// when the read gives them; else the state's whole points unless we control it).
    pub fn vp_to_take(&self, us: Option<&str>) -> f64 {
        if self.vp_rows.is_empty() {
            return if us.is_some() && self.controller.as_deref() == us {
                0.0
            } else {
                self.vp
            };
        }
        self.vp_rows
            .iter()
            .filter(|(c, _, _)| us.is_none() || c.as_deref() != us)
            .map(|(_, v, _)| v)
            .sum()
    }

    /// As `vp_to_take`, less the provinces on `line` (our front's line holds them: the game draws
    /// no offensive to a province on the line). Without province rows: the whole `vp_to_take`.
    pub fn vp_beyond(&self, us: Option<&str>, line: &BTreeSet<ProvId>) -> f64 {
        if self.vp_rows.is_empty() || self.vp_rows.iter().any(|r| r.2.is_none()) {
            return self.vp_to_take(us);
        }
        self.vp_rows
            .iter()
            .filter(|(c, _, p)| {
                (us.is_none() || c.as_deref() != us) && p.is_some_and(|p| !line.contains(&p))
            })
            .map(|(_, v, _)| v)
            .sum()
    }
}

/// A land border with one neighbour country (hoi4_wars borders[]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Border {
    pub tag: String,
    pub hostile: bool,
    pub own_states: Vec<StateId>,
    pub their_states: Vec<StateId>,
    pub their_divs: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BattleSide {
    pub divisions: Vec<(String, f64)>, // (id, org in organisation points or share)
    pub org_mean: Option<f64>,
    pub hours_until_broken: Option<f64>,
    pub engaged: u32,
    pub reserve: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Battle {
    pub id: i64,
    pub province: Option<ProvId>,
    pub state: Option<StateId>,
    pub we_attack: bool,
    pub we_win: Option<bool>,
    pub ours: BattleSide,
    pub theirs: BattleSide,
    pub terrain: Option<String>,
}

/// Map facts of one province (static, from the map files).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prov {
    pub id: ProvId,
    pub state: StateId,
    pub terrain: String,
    /// (neighbour, river attack penalty when crossing to it, e.g. -0.3; 0 none)
    pub neighbours: Vec<(ProvId, f64)>,
    pub coastal: bool,
    pub forts: f64,
    /// the terrain's attack modifier for an attacker into it, when the read gives it
    pub attack_mod: Option<f64>,
    pub width: Option<f64>,
    /// the terrain's movement cost (province graph `movement_cost`), when read
    pub movement_cost: Option<f64>,
}

/// Template facts: fast or not, and combat stats relative to a line infantry division, from
/// hoi4_sim when the game files are loaded, else from plan rows (`units.templates`), else from
/// the division's equipment archetypes (a heuristic, marked as such).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TemplateFacts {
    pub fast: bool,
    pub attack: f64,
    pub defence: f64,
    pub breakthrough: f64,
    pub width: f64,
    pub paratroopers: bool,
    pub marines: bool,
    /// march speed [km/h] (the template's maximum_speed, from the sim or plan rows), when known
    pub speed: Option<f64>,
    /// the template's hardness (0..1, from the sim), when known
    pub hardness: Option<f64>,
    /// the role its statistics give (None: the facts do not say, e.g. a plan row without them)
    pub role: Option<Role>,
}

#[derive(Clone, Debug, Default)]
pub struct TemplateBook {
    pub by_name: HashMap<String, TemplateFacts>,
    /// the exact statistics of own templates (`hoi4_sim op=division` stats) with the hour read:
    /// what mobile.rs classes the templates by
    pub real: HashMap<String, (GameHour, Value)>,
    /// the hour of the last mobile rows (mobile.rs, once a game day)
    pub mobile_row_hour: Option<GameHour>,
    /// per template the statistics its held equipment gives (the divisions section's
    /// `template_stats`, from hoi4_supply, every hour): the always-present source of roles
    pub held: HashMap<String, Value>,
    /// the role each template's statistics give (held or sim), before a plan row's `fast` decides
    pub stat_role: HashMap<String, Role>,
}

impl TemplateBook {
    pub fn facts(&self, template: Option<&str>) -> TemplateFacts {
        template
            .and_then(|t| self.by_name.get(t))
            .cloned()
            .unwrap_or(TemplateFacts {
                fast: false,
                attack: 1.0,
                defence: 1.0,
                breakthrough: 1.0,
                width: 20.0,
                paratroopers: false,
                marines: false,
                speed: None,
                hardness: None,
                role: None,
            })
    }

    /// Plan rows `units.templates: {name: {fast, attack, defence, breakthrough, width,
    /// paratroopers, marines}}` (all optional).
    pub fn from_plan(plan: &Value) -> TemplateBook {
        let mut b = TemplateBook::default();
        if let Some(m) = plan["units"]["templates"].as_object() {
            for (k, v) in m {
                b.by_name.insert(
                    k.clone(),
                    TemplateFacts {
                        fast: v["fast"].as_bool().unwrap_or(false),
                        attack: v["attack"].as_f64().unwrap_or(1.0),
                        defence: v["defence"].as_f64().unwrap_or(1.0),
                        breakthrough: v["breakthrough"].as_f64().unwrap_or(1.0),
                        width: v["width"].as_f64().unwrap_or(20.0),
                        paratroopers: v["paratroopers"].as_bool().unwrap_or(false),
                        marines: v["marines"].as_bool().unwrap_or(false),
                        speed: v["speed"]
                            .as_f64()
                            .or(v["maximum_speed"].as_f64())
                            .filter(|x| *x > 0.0),
                        hardness: v["hardness"].as_f64(),
                        role: None,
                    },
                );
            }
        }
        b
    }
}

/// HEURISTIC (stated): a division whose held equipment includes an archetype of a motor or a
/// tracked chassis is fast. The vanilla archetype names carry these stems and mods keep them;
/// a template with known facts (sim or plan) overrides this.
pub fn fast_by_equipment(row: &Value) -> bool {
    row["equipment"].as_array().is_some_and(|eq| {
        eq.iter().any(|e| {
            let a = e["archetype"].as_str().unwrap_or("");
            (e["have"].as_f64().unwrap_or(1.0) > 0.0)
                && ["motorized", "mechanized", "armor", "tank", "chassis"]
                    .iter()
                    .any(|s| a.contains(s))
        })
    })
}

/// HEURISTIC (stated), only without template statistics: the role a division row's held
/// equipment gives. A motor or tracked archetype held makes it fast (armour when the archetype is
/// armour or a chassis); an equipment list without one makes it line; no equipment list read:
/// `Unknown`.
pub fn role_by_equipment(row: &Value) -> Role {
    let Some(eq) = row["equipment"].as_array() else {
        return Role::Unknown;
    };
    let held = |stems: &[&str]| {
        eq.iter().any(|e| {
            let a = e["archetype"].as_str().unwrap_or("");
            e["have"].as_f64().unwrap_or(1.0) > 0.0 && stems.iter().any(|s| a.contains(s))
        })
    };
    if held(&["armor", "tank", "chassis"]) {
        Role::Armour
    } else if fast_by_equipment(row) {
        Role::Motorised
    } else {
        Role::Line
    }
}

#[derive(Clone, Debug, Default)]
pub struct World {
    pub hour: GameHour,
    /// enemy divisions shown per enemy province next to ours (hoi4_wars
    /// `enemy_divisions_by_province`); None: not read (a gap is then UNKNOWN, never assumed)
    pub enemy_at: Option<HashMap<ProvId, f64>>,
    /// the enemy-held states that per-province read covers (a province of another state is UNKNOWN)
    pub enemy_at_states: BTreeSet<StateId>,
    pub player: Option<String>,
    pub divs: Vec<Div>,
    pub div_index: HashMap<String, usize>,
    pub armies: Vec<Army>,
    pub army_index: HashMap<String, usize>,
    /// the divisions the armies read itself names outside every army (its `unassigned` rows):
    /// only these are folded or made into armies; a division another read lists without an army
    /// is not unassigned on that alone (a live bed's first picture named its divisions and none
    /// of the armies' members: one army created per state, every one diverged)
    pub unassigned: BTreeSet<usize>,
    pub groups: Vec<Group>,
    pub states: HashMap<StateId, StateInfo>,
    /// state adjacency (symmetric) as far as the reads give it
    pub adj: HashMap<StateId, BTreeSet<StateId>>,
    /// enemy-held state -> the own states it truly touches (hoi4_wars enemy_held_adjacent_states;
    /// `adj` also links every border state of a country to every other)
    pub touch: HashMap<StateId, BTreeSet<StateId>>,
    pub borders: Vec<Border>,
    /// countries at war with us that have not capitulated (a capitulated enemy holds no land we
    /// fight for: every land decision that asks "at war with X" asks this set)
    pub enemies: BTreeSet<String>,
    /// enemies that have capitulated (the wars read's `capitulated` list and per-war flags); they
    /// are in neither `enemies` nor `hostile`
    pub capitulated: BTreeSet<String>,
    /// countries treated as hostile (war, occupation, or passed in the wars read's `enemies`)
    pub hostile: BTreeSet<String>,
    pub battles: Vec<Battle>,
    /// whether the battles were read this hour
    pub battles_read: bool,
    /// enemy -> (its surrender progress, its limit), from the wars read
    pub surrender: BTreeMap<String, (f64, f64)>,
    pub provs: HashMap<ProvId, Prov>,
    pub state_provs: HashMap<StateId, Vec<ProvId>>,
    /// expected army attack factor from the weather per state (-0.4 = 40% less), when read
    pub weather_attack: HashMap<StateId, f64>,
    /// own air superiority share per state (0..1), when read or planned
    pub air_share: HashMap<StateId, f64>,
    /// what was not read this hour (section or extra name -> reason)
    pub unread: BTreeMap<String, String>,
    /// expected enemy divisions per enemy state from the enemy reader (exec_enemy):
    /// what the enemy is expected to bring in the next days, from what a player can see. Read
    /// from the extra `enemy_estimate {}` (rows {state_id, expected_divisions}) or the plan's
    /// `units.threat`; absent = only what is seen now.
    pub threat: HashMap<StateId, f64>,
    /// per segment key ("<own_state>:<tag>") the enemy reader's (expected, worst, horizon hours)
    /// (exec_enemy); its attack probability is not read (uncalibrated: it did not rank outcomes on
    /// the replay)
    pub seg_threat: HashMap<String, (f64, f64, i64)>,
    /// per enemy at war: what it adds a day (None: unknown) and its faction, from the enemy
    /// reader's memory (`enemy_estimate {}` growth rows); an enemy without a row is unknown
    pub enemy_growth: HashMap<String, (Option<f64>, Option<String>)>,
    /// per enemy: a foe division's value against one of ours (odds::side_value_by_battles over
    /// this war's ended battles against it); an enemy without one is valued at the neutral prior
    pub side: BTreeMap<String, super::odds::SideValue>,
    /// per foe: its divisions-weighted mix as a player can know it (foe_side.rs); our divisions'
    /// classes against it come from their held statistics (front.rs fighter_of)
    pub foe_facts: BTreeMap<String, super::odds::SideFacts>,
    /// our line template (the most fielded with held statistics): the class reference against a foe
    pub own_line: Option<String>,
    /// where the reserve stands (the last allocation's reserve segment's own state)
    pub reserve_state: Option<StateId>,
    /// what the reserve is to march: its speed, kind, and whether strategic redeployment is offered
    pub mover: super::march::Mover,
    pub march: super::march::MarchParams,
    /// state centres in map pixels (`hoi4_states` rows x, z) and infrastructure levels
    pub state_centre: HashMap<StateId, (f64, f64)>,
    pub state_infra: HashMap<StateId, f64>,
    /// per own coastal state the enemy reader's (expected, worst, horizon hours) of a landing;
    /// its attack probability is not read (uncalibrated)
    pub coast_threat: BTreeMap<StateId, (f64, f64, i64)>,
    /// operation -> own border state -> divisions its supply carries beyond those standing there
    /// (the supply lane's `supply:axes` row of the last game day; None: UNKNOWN carry). Empty:
    /// the row is absent or stale (every axis UNKNOWN)
    pub supply_axes: BTreeMap<String, BTreeMap<StateId, Option<i64>>>,
}

fn u32_of(v: &Value) -> Option<u32> {
    v.as_u64()
        .map(|x| x as u32)
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

fn states_of(v: &Value) -> Vec<StateId> {
    v.as_array()
        .map(|a| a.iter().filter_map(u32_of).collect())
        .unwrap_or_default()
}

fn tag_of(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::to_string)
        .or_else(|| v["tag"].as_str().map(str::to_string))
}

fn plan_order(v: &Value) -> PlanOrder {
    plan_order_of(v, "")
}

/// A plan row; `kind` when the row names none (an offensive under a front carries no kind).
fn plan_order_of(v: &Value, kind: &str) -> PlanOrder {
    let line = &v["line"];
    let target = &v["target"];
    let mut states = states_of(&line["states"]);
    if states.is_empty() {
        states = states_of(&v["states"]);
    }
    if states.is_empty() {
        states = states_of(&target["states"]);
    }
    let provinces = line["ids"]
        .as_array()
        .or_else(|| v["path_ids"].as_array())
        .map(|a| a.iter().filter_map(u32_of).collect())
        .unwrap_or_default();
    PlanOrder {
        id: v["id"].as_i64().unwrap_or(0),
        kind: v["kind"].as_str().unwrap_or(kind).to_string(),
        divisions: v["divisions"].as_u64().unwrap_or(0) as u32,
        executing: v["executing"].as_bool().unwrap_or(false),
        states,
        provinces,
        children: v["offensives"]
            .as_array()
            .map(|a| a.iter().map(|o| plan_order_of(o, "offensive")).collect())
            .unwrap_or_default(),
        on_line: line["divisions_on_line"].as_u64().map(|n| n as u32),
        division_ids: v["division_ids"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|d| d.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        target_provinces: target["provinces"].as_u64().unwrap_or(0) as u32,
    }
}

/// A ratio field that may be given as [current, max], as a share, or as points with a max beside.
fn ratio(row: &Value, key: &str, ratio_key: &str, max_key: &str) -> Option<f64> {
    if let Some(r) = row[ratio_key].as_f64() {
        return Some(r);
    }
    let v = &row[key];
    if let Some(a) = v.as_array() {
        let (c, m) = (a.first()?.as_f64()?, a.get(1)?.as_f64()?);
        return (m > 0.0).then_some(c / m);
    }
    let c = v.as_f64()?;
    match row[max_key].as_f64() {
        Some(m) if m > 0.0 => Some(c / m),
        _ if c <= 1.5 => Some(c),
        _ => None,
    }
}

impl World {
    /// The role of own division `i` (index into `divs`): the one call every decision uses to ask
    /// what a division is for (armour axis, attack candidates, exploitation, holding ground).
    pub fn role(&self, i: usize) -> Role {
        self.divs.get(i).map_or(Role::Unknown, |d| d.role)
    }

    /// The state a province lies in, from the kept province graph (else the state's province
    /// lists): every move names its target's state (the move tool refuses one without it).
    pub fn state_of_prov(&self, p: ProvId) -> Option<StateId> {
        self.provs.get(&p).map(|x| x.state).or_else(|| {
            self.state_provs
                .iter()
                .find(|(_, v)| v.contains(&p))
                .map(|(s, _)| *s)
        })
    }

    /// Read the picture. `book` gives template facts; `plan` may carry `units.air_share`
    /// ({state: share}) when no air read exists.
    pub fn from_picture(pic: &Picture, book: &TemplateBook, plan: &Value) -> World {
        let mut w = World {
            hour: pic.hour,
            ..Default::default()
        };
        if let Some(clock) = pic.body("clock") {
            w.player = clock["player"]
                .as_str()
                .or(clock["tag"].as_str())
                .map(str::to_string);
        }
        match pic.body("armies") {
            Some(a) => w.read_armies(a),
            None => {
                w.unread
                    .insert("armies".into(), "section absent or in error".into());
            }
        }
        // per-division rows: the snapshot's `divisions` section (one row per own division, built
        // by the server from supply, battles and controllers), else the module read, else supply
        let rows = pic
            .body("divisions")
            .filter(|d| d["divisions"].is_array())
            .cloned()
            .map(|b| (b, false))
            .or_else(|| {
                pic.extra_of("hoi4_army_state")
                    .next()
                    .cloned()
                    .map(|b| (b, true))
            })
            .or_else(|| {
                pic.extra_of("hoi4_supply")
                    .next()
                    .cloned()
                    .map(|b| (b, false))
            });
        match rows {
            Some((b, module)) => w.read_division_rows(&b, module, book),
            None => {
                w.unread.insert(
                    "divisions".into(),
                    "no hoi4_supply {} or hoi4_army_state {} read".into(),
                );
            }
        }
        match pic.body("wars") {
            Some(b) => w.read_wars(b),
            None => {
                w.unread
                    .insert("wars".into(), "section absent or in error".into());
            }
        }
        if let Some(b) = pic.body("battles") {
            w.battles_read = true;
            w.read_battles(b);
        }
        for g in pic.extra_of("hoi4_province_graph") {
            w.read_graph(g);
        }
        for wx in pic.extra_of("hoi4_weather") {
            w.read_weather(wx);
        }
        for e in pic.extra_of("enemy_estimate") {
            for r in e["growth"].as_array().into_iter().flatten() {
                if let Some(t) = r["tag"].as_str() {
                    w.enemy_growth.insert(
                        t.to_string(),
                        (
                            r["per_day"].as_f64().map(|x| x.max(0.0)),
                            r["faction"].as_str().map(str::to_string),
                        ),
                    );
                }
            }
            for r in e["segments"].as_array().into_iter().flatten() {
                let (Some(k), Some(x)) = (r["key"].as_str(), r["expected"].as_f64()) else {
                    continue;
                };
                let worst = r["worst"].as_f64().unwrap_or(x).max(x);
                let horizon = r["horizon_h"].as_i64().unwrap_or(7 * 24);
                w.seg_threat
                    .insert(k.to_string(), (x.max(0.0), worst.max(0.0), horizon));
            }
            for r in e["coasts"].as_array().into_iter().flatten() {
                if let Some(s) = u32_of(&r["own_state"]) {
                    let x = r["expected"].as_f64().unwrap_or(0.0).max(0.0);
                    let worst = r["worst"].as_f64().unwrap_or(x).max(x);
                    let horizon = r["horizon_h"].as_i64().unwrap_or(30 * 24);
                    w.coast_threat.insert(s, (x, worst, horizon));
                }
            }
            for r in e["states"].as_array().into_iter().flatten() {
                if let (Some(s), Some(x)) =
                    (u32_of(&r["state_id"]), r["expected_divisions"].as_f64())
                {
                    w.threat.insert(s, x.max(0.0));
                }
            }
        }
        w.march = super::march::MarchParams::from_plan(plan);
        for b in pic.extra_of("hoi4_states") {
            w.read_states(b);
        }
        if let Some(m) = plan["units"]["threat"].as_object() {
            for (k, v) in m {
                if let (Ok(s), Some(x)) = (k.parse::<u32>(), v.as_f64()) {
                    w.threat.insert(s, x.max(0.0));
                }
            }
        }
        if let Some(m) = plan["units"]["air_share"].as_object() {
            for (k, v) in m {
                if let (Ok(s), Some(x)) = (k.parse::<u32>(), v.as_f64()) {
                    w.air_share.insert(s, x.clamp(0.0, 1.0));
                }
            }
        }
        w
    }

    fn read_armies(&mut self, a: &Value) {
        for row in a["armies"].as_array().into_iter().flatten() {
            let name = row["army"].as_str().unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            let mut army = Army {
                name: name.clone(),
                group: row["army_group"]
                    .as_str()
                    .or(row["group"].as_str())
                    .map(str::to_string),
                commander: row["commander"].as_str().map(str::to_string),
                limit: row["division_limit"].as_u64().unwrap_or(24) as u32,
                executing: row["plan_executing"]
                    .as_bool()
                    .or(row["executing"].as_bool())
                    .unwrap_or(false),
                main_state: u32_of(&row["main_state"]),
                planning: row["planning"]["mean"].as_f64().unwrap_or(0.0),
                orders: row["plan"]
                    .as_array()
                    .or(row["orders"].as_array())
                    .map(|p| p.iter().map(plan_order).collect())
                    .unwrap_or_default(),
                ..Default::default()
            };
            if let Some(m) = row["states"].as_object() {
                for (k, v) in m {
                    if let (Ok(s), Some(n)) = (k.parse::<u32>(), v.as_u64()) {
                        army.states.insert(s, n as u32);
                    }
                }
            }
            for d in row["divisions"].as_array().into_iter().flatten() {
                let id = d.as_str().or(d["id"].as_str()).unwrap_or("").to_string();
                if id.is_empty() {
                    continue;
                }
                let i = self.add_div(&id);
                self.divs[i].army = Some(name.clone());
                army.divs.push(i);
            }
            self.army_index.insert(name, self.armies.len());
            self.armies.push(army);
        }
        for d in a["unassigned"].as_array().into_iter().flatten() {
            if let Some(id) = d.as_str().or(d["id"].as_str()) {
                let i = self.add_div(id);
                self.unassigned.insert(i);
            }
        }
        for row in a["unassigned_by_state"].as_array().into_iter().flatten() {
            let st = u32_of(&row["state_id"]);
            for d in row["division_ids"].as_array().into_iter().flatten() {
                if let Some(id) = d.as_str().or(d["id"].as_str()) {
                    let i = self.add_div(id);
                    self.unassigned.insert(i);
                    if self.divs[i].state.is_none() {
                        self.divs[i].state = st;
                    }
                }
            }
        }
        for g in a["army_groups"].as_array().into_iter().flatten() {
            let name = g["army_group"].as_str().unwrap_or("").to_string();
            if name.is_empty() {
                continue;
            }
            let armies = self
                .armies
                .iter()
                .filter(|x| x.group.as_deref() == Some(name.as_str()))
                .map(|x| x.name.clone())
                .collect();
            self.groups.push(Group {
                name,
                marshal: g["field_marshal"].as_str().map(str::to_string),
                limit: g["army_limit"].as_u64().unwrap_or(5) as u32,
                armies,
                orders: g["plan"]
                    .as_array()
                    .map(|p| p.iter().map(plan_order).collect())
                    .unwrap_or_default(),
            });
        }
    }

    fn add_div(&mut self, id: &str) -> usize {
        if let Some(i) = self.div_index.get(id) {
            return *i;
        }
        let i = self.divs.len();
        self.divs.push(Div {
            id: id.to_string(),
            org: 1.0,
            strength: 1.0,
            supply: 1.0,
            ..Default::default()
        });
        self.div_index.insert(id.to_string(), i);
        i
    }

    fn read_division_rows(&mut self, b: &Value, module: bool, book: &TemplateBook) {
        // the module read names armies by id: map ids to names when it lists them
        let army_names: HashMap<String, String> = b["armies"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                Some((
                    a["id"].as_str()?.to_string(),
                    a["name"].as_str()?.to_string(),
                ))
            })
            .collect();
        let mut unclassified: BTreeSet<String> = BTreeSet::new();
        for row in b["divisions"].as_array().into_iter().flatten() {
            let Some(id) = row["id"].as_str() else {
                continue;
            };
            let i = self.add_div(id);
            let army = row["army"]
                .as_str()
                .map(|a| army_names.get(a).cloned().unwrap_or_else(|| a.to_string()));
            let d = &mut self.divs[i];
            if d.army.is_none() {
                d.army = army;
            }
            d.province = u32_of(&row["province_id"]).or_else(|| u32_of(&row["province"]));
            d.state = u32_of(&row["state_id"]).or_else(|| u32_of(&row["state"]));
            d.org = ratio(
                row,
                "organisation",
                "organisation_ratio",
                "organisation_max_template",
            )
            .unwrap_or(1.0);
            d.strength = ratio(row, "strength", "hp_percent", "hp_max").unwrap_or(1.0);
            d.supply = row["supply_ratio"]
                .as_f64()
                .or_else(|| row["supply_percent"].as_f64().map(|p| p / 100.0))
                .unwrap_or(1.0);
            d.supply_read = row["supply_ratio"].is_f64() || row["supply_percent"].is_f64();
            d.supply_need = row["supply_need"].as_f64();
            // the divisions section names the battle a division fights in (`combat`, null when none)
            d.in_combat = row["in_combat"].as_bool().unwrap_or(false) || row["combat"].is_object();
            d.heading = u32_of(&row["heading_province"])
                .or_else(|| u32_of(&row["heading"]))
                .or_else(|| u32_of(&row["moving_to"]))
                .filter(|h| Some(*h) != d.province && *h > 0);
            d.plan_order = row["plan_order"].as_i64();
            d.template = row["template"].as_str().map(str::to_string);
            let facts = book.by_name.get(d.template.as_deref().unwrap_or(""));
            d.role = match facts {
                Some(f) => f
                    .role
                    .unwrap_or(if f.fast { Role::Motorised } else { Role::Line }),
                None => role_by_equipment(row),
            };
            let _ = module;
            d.fast = d.role.fast();
            if d.role == Role::Unknown {
                unclassified.insert(
                    d.template
                        .clone()
                        .unwrap_or_else(|| "(no template read)".into()),
                );
            }
            d.read = true;
        }
        if !unclassified.is_empty() {
            self.unread.insert(
                "template_unclassified".into(),
                format!(
                    "no statistics and no held equipment read for template(s) {}: their divisions count as no fast division",
                    unclassified.into_iter().collect::<Vec<_>>().join(", ")
                ),
            );
        }
        // states of divisions fill the army's state counts when the armies read had none
        for a in &mut self.armies {
            if a.states.is_empty() {
                for &i in &a.divs {
                    if let Some(s) = self.divs[i].state {
                        *a.states.entry(s).or_default() += 1;
                    }
                }
            }
        }
    }

    fn state_mut(&mut self, id: StateId) -> &mut StateInfo {
        self.states.entry(id).or_insert_with(|| StateInfo {
            id,
            ..Default::default()
        })
    }

    fn link(&mut self, a: StateId, b: StateId) {
        if a == b {
            return;
        }
        self.adj.entry(a).or_default().insert(b);
        self.adj.entry(b).or_default().insert(a);
    }

    fn read_wars(&mut self, b: &Value) {
        let wars = &b["wars"];
        // the enemy divisions the player's map shows per province of enemy-held states next to ours
        if let Some(m) = b["enemy_divisions_by_province"].as_object() {
            let at = self.enemy_at.get_or_insert_with(HashMap::new);
            for (st, provs) in m {
                if let Ok(st) = st.parse::<StateId>() {
                    self.enemy_at_states.insert(st);
                }
                for (p, n) in provs.as_object().into_iter().flatten() {
                    if let (Ok(p), Some(n)) = (p.parse::<ProvId>(), n.as_f64()) {
                        at.insert(p, n);
                    }
                }
            }
        }
        for e in wars["enemies"].as_array().into_iter().flatten() {
            if let Some(t) = tag_of(e) {
                self.enemies.insert(t);
            }
        }
        for w in wars["wars"].as_array().into_iter().flatten() {
            if let Some(t) = tag_of(&w["enemy"]) {
                if let (Some(p), Some(l)) = (
                    w["enemy_surrender_progress"].as_f64(),
                    w["enemy_surrender_progress_limit"].as_f64(),
                ) {
                    self.surrender.insert(t.clone(), (p, l));
                }
                self.enemies.insert(t);
            }
        }
        for h in b["hostile_tags"].as_array().into_iter().flatten() {
            if let Some(t) = tag_of(h) {
                self.hostile.insert(t);
            }
        }
        // A CAPITULATED ENEMY IS NO LONGER FOUGHT (a live campaign: the first enemy capitulated
        // and stayed in the enemies list, so its operation restarted three times against nothing,
        // its border kept a front and its fallbacks, and the next front got nothing for months)
        for t in wars["capitulated"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(tag_of)
        {
            self.capitulated.insert(t);
        }
        for w in wars["wars"].as_array().into_iter().flatten() {
            if w["enemy_capitulated"] == json!(true) {
                if let Some(t) = tag_of(&w["enemy"]) {
                    self.capitulated.insert(t);
                }
            }
        }
        for pe in [&wars["per_enemy"], &b["per_enemy"]] {
            let rows = pe
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| Some((tag_of(&r["enemy"])?, r)));
            let keyed = pe
                .as_object()
                .into_iter()
                .flatten()
                .map(|(t, r)| (t.clone(), r));
            for (t, r) in rows.chain(keyed) {
                if r["capitulated"] == json!(true) {
                    self.capitulated.insert(t);
                }
            }
        }
        self.hostile.extend(self.enemies.iter().cloned());
        for t in &self.capitulated {
            self.enemies.remove(t);
            self.hostile.remove(t);
        }
        let player = self.player.clone();
        for row in b["borders"].as_array().into_iter().flatten() {
            let tag = row["neighbour_tag"].as_str().unwrap_or("").to_string();
            let own = states_of(&row["own_border_states"]);
            let theirs = states_of(&row["neighbour_states"]);
            for &o in &own {
                let s = self.state_mut(o);
                if s.controller.is_none() {
                    s.controller = player.clone().or(Some(String::new()));
                }
                for &t in &theirs {
                    self.link(o, t);
                }
            }
            for &t in &theirs {
                let s = self.state_mut(t);
                if s.controller.is_none() {
                    s.controller = Some(tag.clone());
                }
            }
            self.borders.push(Border {
                hostile: row["hostile"].as_bool().unwrap_or(false)
                    && !self.capitulated.contains(&tag),
                their_divs: row["hostile_divisions_in_border_states"]
                    .as_f64()
                    .or_else(|| row["neighbour_divisions_in_border_states"].as_f64()),
                tag,
                own_states: own,
                their_states: theirs,
            });
        }
        for row in b["enemy_held_adjacent_states"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let Some(id) = u32_of(&row["state_id"]) else {
                continue;
            };
            let s = self.state_mut(id);
            s.controller = row["controller"]
                .as_str()
                .map(str::to_string)
                .or(s.controller.take());
            s.owner = row["owner"].as_str().map(str::to_string);
            s.name = row["name"].as_str().unwrap_or("").to_string();
            s.enemy_divs = row["enemy_divisions"].as_f64().or(s.enemy_divs);
            if let Some(vp) = row["victory_points"].as_f64() {
                s.vp = vp;
            }
            for o in states_of(&row["adjacent_own_states"]) {
                self.touch.entry(id).or_default().insert(o);
                self.link(id, o);
                // the read calls it own: controlled by us unless another read said otherwise
                let os = self.state_mut(o);
                if os.controller.is_none() {
                    os.controller = player.clone().or(Some(String::new()));
                }
            }
        }
        for key in ["threatened_own_states", "occupied_own_states"] {
            for row in b[key].as_array().into_iter().flatten() {
                let Some(id) = u32_of(&row["state_id"]) else {
                    continue;
                };
                let s = self.state_mut(id);
                s.name = row["name"].as_str().unwrap_or("").to_string();
                s.owner = row["owner"].as_str().map(str::to_string).or(player.clone());
                s.controller = row["controller"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| s.controller.clone())
                    .or(player.clone());
                if key == "occupied_own_states" {
                    s.enemy_divs = row["enemy_divisions"].as_f64().or(s.enemy_divs);
                }
                for h in states_of(&row["adjacent_hostile_states"]) {
                    self.link(id, h);
                }
            }
        }
    }

    fn read_battles(&mut self, b: &Value) {
        for row in b["list"].as_array().into_iter().flatten() {
            let ours_attack = row["our_side"].as_str() == Some("attacker");
            let side = |s: &Value| BattleSide {
                divisions: s["engaged_divisions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|d| {
                        Some((
                            d["id"].as_str()?.to_string(),
                            d["org"].as_f64().unwrap_or(0.0),
                        ))
                    })
                    .collect(),
                org_mean: s["org_engaged_mean"].as_f64(),
                // the recent loss rate (the last two reads) before the battle's average: a battle
                // turning shows in it first (hoi4_battles hours_until_broken_recent)
                hours_until_broken: s["hours_until_broken_recent"]
                    .as_f64()
                    .or(s["hours_until_broken"].as_f64()),
                engaged: s["engaged"].as_u64().unwrap_or(0) as u32,
                reserve: s["reserve"].as_u64().unwrap_or(0) as u32,
            };
            let (a, d) = (side(&row["attacker"]), side(&row["defender"]));
            let winning = row["winning"].as_str();
            self.battles.push(Battle {
                id: row["id"].as_i64().unwrap_or(0),
                province: u32_of(&row["province"]),
                state: u32_of(&row["state"]),
                we_attack: ours_attack,
                we_win: winning.map(|w| (w == "attacker") == ours_attack),
                ours: if ours_attack { a.clone() } else { d.clone() },
                theirs: if ours_attack { d } else { a },
                terrain: row["terrain"].as_str().map(str::to_string),
            });
        }
        // divisions engaged in a battle are in combat even when the division read did not say
        let ids: Vec<String> = self
            .battles
            .iter()
            .flat_map(|b| b.ours.divisions.iter().map(|(i, _)| i.clone()))
            .collect();
        for id in ids {
            if let Some(&i) = self.div_index.get(&id) {
                self.divs[i].in_combat = true;
            }
        }
    }

    /// State rows of `hoi4_states` (a country query): centre (x, z) and infrastructure level.
    pub fn read_states(&mut self, b: &Value) {
        let rows = b["states"]
            .as_array()
            .or_else(|| b["rows"].as_array())
            .or_else(|| b.as_array());
        for r in rows.into_iter().flatten() {
            let Some(s) = u32_of(&r["state_id"]).or_else(|| u32_of(&r["id"])) else {
                continue;
            };
            if let (Some(x), Some(z)) = (r["x"].as_f64(), r["z"].as_f64()) {
                self.state_centre.insert(s, (x, z));
            }
            if let Some(i) = r["buildings"]["infrastructure"]
                .as_f64()
                .or_else(|| r["infrastructure"].as_f64())
            {
                self.state_infra.insert(s, i);
            }
            // victory points (a number, or [{province, value, controller}]) and who holds the state
            // (a live bed: the rows are {province, victory_points, controller} and the state's sum
            // is victory_points_total; read as 0, Warsaw was no objective and every line aimed at
            // border states)
            let vp = r["victory_points_total"]
                .as_f64()
                .or_else(|| r["victory_points"].as_f64())
                .or_else(|| {
                    r["victory_points"].as_array().map(|a| {
                        a.iter()
                            .filter_map(|v| {
                                v["value"]
                                    .as_f64()
                                    .or_else(|| v["victory_points"].as_f64())
                                    .or(v.as_f64())
                            })
                            .sum()
                    })
                });
            let owner = r["owner"]
                .as_str()
                .or(r["owner"]["tag"].as_str())
                .map(str::to_string);
            let controller = r["controller"]
                .as_str()
                .or(r["controller"]["tag"].as_str())
                .map(str::to_string);
            if vp.is_some() || owner.is_some() || controller.is_some() {
                let st = self.state_mut(s);
                if let Some(v) = vp {
                    st.vp = st.vp.max(v);
                }
                let rows: Vec<(Option<String>, f64, Option<ProvId>)> = r["victory_points"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| {
                        Some((
                            v["controller"].as_str().map(str::to_string),
                            v["victory_points"]
                                .as_f64()
                                .or_else(|| v["value"].as_f64())?,
                            v["province"].as_u64().map(|p| p as ProvId),
                        ))
                    })
                    .collect();
                if !rows.is_empty() {
                    st.vp_rows = rows;
                }
                if st.owner.is_none() {
                    st.owner = owner;
                }
                if st.controller.is_none() {
                    st.controller = controller;
                }
            }
        }
    }

    /// Hours for the reserve at `from` to reach `to` (computed march; see march.rs).
    pub fn reserve_hours(&self, from: StateId, to: StateId) -> Option<f64> {
        super::march::hours(self, &self.march, &self.mover, from, to)
    }

    fn read_graph(&mut self, g: &Value) {
        for p in g["provinces"].as_array().into_iter().flatten() {
            self.read_graph_row(p);
        }
    }

    /// The province graph kept from earlier hours (the map does not change; the graph is asked
    /// once per new state): every kept province this hour's answer did not carry. Without it the
    /// state-to-province map holds only the states asked this hour, and every later defence
    /// answer finds no province.
    pub fn add_kept_graph(&mut self, rows: &BTreeMap<u32, Value>) {
        for (id, p) in rows {
            if !self.provs.contains_key(id) {
                self.read_graph_row(p);
            }
        }
    }

    fn read_graph_row(&mut self, p: &Value) {
        let Some(id) = u32_of(&p["province"]) else {
            return;
        };
        let state = u32_of(&p["state_id"]).unwrap_or(0);
        let rivers: HashMap<u32, f64> = p["borders"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| {
                Some((
                    u32_of(&b["province"])?,
                    b["river_attack_penalty"].as_f64().unwrap_or(0.0),
                ))
            })
            .collect();
        let neighbours = p["neighbours"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(u32_of)
            .map(|n| (n, rivers.get(&n).copied().unwrap_or(0.0)))
            .collect();
        let forts = p["forts_in_history"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|f| f["level"].as_f64().or(f.as_f64()))
                    .fold(0.0, f64::max)
            })
            .unwrap_or(0.0);
        self.provs.insert(
            id,
            Prov {
                id,
                state,
                terrain: p["terrain"].as_str().unwrap_or("").to_string(),
                neighbours,
                coastal: p["coastal"].as_bool().unwrap_or(false),
                forts,
                attack_mod: p["attack_modifier"].as_f64(),
                movement_cost: p["movement_cost"].as_f64(),
                width: p["combat_width"].as_f64(),
            },
        );
        let v = self.state_provs.entry(state).or_default();
        if !v.contains(&id) {
            v.push(id);
        }
    }

    /// hoi4_weather: per region its expected army attack factor; a row naming its states (or a
    /// read asked for exactly one state) applies to them; the summary's worst factor applies to
    /// every state asked when the rows do not say which state is where.
    fn read_weather(&mut self, wx: &Value) {
        let asked = states_of(&wx["states"]);
        let mut any = false;
        for r in wx["regions"].as_array().into_iter().flatten() {
            let f = r["outlook"]["expected_modifiers"]["army_attack_factor"].as_f64();
            let st = states_of(&r["states"]);
            if let Some(f) = f {
                for s in st {
                    self.weather_attack.insert(s, f);
                    any = true;
                }
            }
        }
        if !any {
            if let Some(f) = wx["summary"]["attack_factor_now_worst"].as_f64() {
                for s in asked {
                    self.weather_attack.insert(s, f);
                }
            }
        }
    }

    pub fn is_own(&self, s: StateId) -> bool {
        match (
            self.states.get(&s).and_then(|x| x.controller.as_deref()),
            self.player.as_deref(),
        ) {
            (Some(c), Some(p)) => c == p || c.is_empty(),
            (Some(c), None) => {
                c.is_empty()
                    || !self.hostile.contains(c) && !self.borders.iter().any(|b| b.tag == c)
            }
            _ => false,
        }
    }

    pub fn controller(&self, s: StateId) -> Option<&str> {
        self.states
            .get(&s)
            .and_then(|x| x.controller.as_deref())
            .filter(|c| !c.is_empty())
    }

    /// Own divisions per state (from division rows, else the armies' state counts).
    pub fn own_divs_by_state(&self) -> HashMap<StateId, Vec<usize>> {
        let mut m: HashMap<StateId, Vec<usize>> = HashMap::new();
        for (i, d) in self.divs.iter().enumerate() {
            if let Some(s) = d.state {
                m.entry(s).or_default().push(i);
            }
        }
        if m.is_empty() {
            // no division rows: the armies' counts stand for anonymous divisions
            for a in &self.armies {
                let mut it = a.divs.iter();
                for (s, n) in &a.states {
                    for _ in 0..*n {
                        if let Some(&i) = it.next() {
                            m.entry(*s).or_default().push(i);
                        }
                    }
                }
            }
        }
        m
    }

    /// The army a division belongs to.
    pub fn army_of(&self, div: usize) -> Option<&Army> {
        self.divs[div]
            .army
            .as_ref()
            .and_then(|a| self.army_index.get(a))
            .map(|i| &self.armies[*i])
    }

    /// Summary for logs and the live feed.
    pub fn summary(&self) -> Value {
        json!({"divisions": self.divs.len(), "armies": self.armies.len(), "groups": self.groups.len(),
               "enemies": self.enemies, "borders": self.borders.len(), "battles": self.battles.len(),
               "provinces": self.provs.len(), "unread": self.unread})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratio_reads_pairs_shares_and_points() {
        assert_eq!(ratio(&json!({"o": [30.0, 60.0]}), "o", "r", "m"), Some(0.5));
        assert_eq!(ratio(&json!({"r": 0.4}), "o", "r", "m"), Some(0.4));
        assert_eq!(
            ratio(&json!({"o": 30.0, "m": 60.0}), "o", "r", "m"),
            Some(0.5)
        );
        assert_eq!(ratio(&json!({"o": 0.9}), "o", "r", "m"), Some(0.9));
        assert_eq!(ratio(&json!({"o": 45.0}), "o", "r", "m"), None);
    }

    #[test]
    fn fast_by_equipment_needs_a_held_motor_archetype() {
        assert!(fast_by_equipment(
            &json!({"equipment": [{"archetype": "medium_tank_chassis", "have": 10.0}]})
        ));
        assert!(!fast_by_equipment(
            &json!({"equipment": [{"archetype": "infantry_equipment", "have": 10.0}]})
        ));
        assert!(!fast_by_equipment(
            &json!({"equipment": [{"archetype": "motorized_equipment", "have": 0.0}]})
        ));
    }
}
