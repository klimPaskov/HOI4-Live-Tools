//! What a political-power pick (a decision, a law, an adviser, an idea) does, read from the
//! running game's own scripts, and what it is worth to the country.
//!
//! Effects come from the content folder the game reads (mods layered over the install):
//! `common/decisions` (cost, `days_remove`, the decision's `modifier` block, the scripted
//! `complete_effect` / `remove_effect`), `common/ideas` (an idea's `modifier`, `cost`),
//! `common/characters` (an adviser's `cost`, `idea_token` and `traits`) and
//! `common/country_leader` (what each adviser trait grants). A scripted effect this reader does
//! not value (flags, variables, events, influence) is named in `unread`, never guessed.
//!
//! Value is in factory-years: what the effects add to the country's output over their
//! duration, scaled by the country's own factories (`Ctx`, read from the game). The per-modifier
//! shares in [`WEIGHTS`] are the value model (a judgement, not game data); a plan overrides any
//! of them with `value.weights` (modifier -> factory-years per +1.0 held a year, already scaled)
//! and the horizon a held effect counts for with `value.horizon_days`. The army's combat,
//! planning, training and manpower modifiers are priced as the military output they replace.
//! Political power, ideology drift and the experience pools are not converted into factories:
//! they are named as unvalued, so a pick whose worth lies there is the plan's judgement.
use crate::script::{Block, Entry, Val};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// One effect span: modifiers held for `days` (None: while the pick is held).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Part {
    pub modifiers: BTreeMap<String, f64>,
    pub days: Option<f64>,
}

/// What a pick does, from the scripts.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Item {
    /// Political power, where the script names a plain number.
    pub cost: Option<f64>,
    pub parts: Vec<Part>,
    /// One-off effects: stability, war_support, political_power, manpower, the experience pools,
    /// `building:<type>` levels, `resource:<type>` amounts, research bonuses.
    pub once: BTreeMap<String, f64>,
    /// Scripted effects this reader does not value.
    pub unread: Vec<String>,
    /// Events the pick fires: each one's options, of which the player takes one (the best by
    /// value, judged with the country's numbers).
    pub choices: Vec<Vec<Item>>,
}

/// The country the value is judged for (read from the game: hoi4_economy, hoi4_research).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ctx {
    pub military: f64,
    pub civilian: f64,
    pub dockyards: f64,
    pub research_slots: f64,
    /// Game days a held effect counts for.
    pub horizon_days: f64,
    /// The country's own states and their free shared building slots (the state table), for
    /// effects scoped to some states: a state's construction speed counts for its share of
    /// the country's states; an extra slot counts only while slots bind.
    pub states: Option<f64>,
    pub free_slots: Option<f64>,
}

impl Ctx {
    /// From hoi4_economy (`factory_trigger_count`) and the plan's `value.horizon_days`.
    pub(crate) fn from_reads(economy: &Value, research_slots: Option<f64>, plan: &Value) -> Ctx {
        let n = |k: &str| economy["factory_trigger_count"][k].as_f64().unwrap_or(0.0);
        Ctx {
            military: n("military"),
            civilian: n("civilian"),
            dockyards: n("naval"),
            research_slots: research_slots.unwrap_or(0.0),
            horizon_days: plan["value"]["horizon_days"]
                .as_f64()
                .filter(|d| *d > 0.0)
                .unwrap_or(HORIZON_DAYS),
            states: None,
            free_slots: None,
        }
    }

    /// The own states read (hoi4_states rows with `slots.free`).
    pub(crate) fn with_states(mut self, rows: &[Value]) -> Ctx {
        if !rows.is_empty() {
            self.states = Some(rows.len() as f64);
            self.free_slots = Some(
                rows.iter()
                    .filter_map(|r| r["slots"]["free"].as_f64())
                    .sum(),
            );
        }
        self
    }
}

/// The game's own construction numbers: what a civilian factory builds a day (base output) and
/// what a factory costs, so a horizon's construction is civilian x output x days / cost.
const CIV_OUTPUT_PER_DAY: f64 = 5.0;
const FACTORY_COST: f64 = 10800.0;

/// The default horizon a held effect is counted for (a year of output): the value model's.
const HORIZON_DAYS: f64 = 365.0;

/// What one unit of a factory base is: the country's military, civilian or all factories,
/// dockyards or research slots.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Base {
    Military,
    Civilian,
    All,
    Dockyards,
    Slots,
    /// a modifier already counted in factories (civilian_factory_use: factories taken)
    One,
}

/// The value model: factory-years per +1.0 of a modifier held a year, as a share of a base of
/// the country's own (a +10% factory output is a tenth of its military factories for a year;
/// consumer goods take that share of all factories; a research slot is counted as three
/// factories). Construction speed counts for the share of civilian factories a peacetime build
/// queue gives each building kind.
const WEIGHTS: &[(&str, Base, f64)] = &[
    ("industrial_capacity_factory", Base::Military, 1.0),
    ("industrial_capacity_dockyard", Base::Dockyards, 1.0),
    ("industry_free_repair_factor", Base::Military, 0.05),
    (
        "production_factory_max_efficiency_factor",
        Base::Military,
        0.5,
    ),
    (
        "production_factory_efficiency_gain_factor",
        Base::Military,
        0.2,
    ),
    (
        "production_factory_start_efficiency_factor",
        Base::Military,
        0.1,
    ),
    (
        "line_change_production_efficiency_factor",
        Base::Military,
        0.05,
    ),
    ("consumer_goods_factor", Base::All, -1.0),
    // civilian factories a decision occupies while it runs (state development, trade drives)
    ("civilian_factory_use", Base::One, -1.0),
    ("production_speed_buildings_factor", Base::Civilian, 0.9),
    (
        "production_speed_industrial_complex_factor",
        Base::Civilian,
        0.4,
    ),
    ("production_speed_arms_factory_factor", Base::Civilian, 0.3),
    ("production_speed_dockyard_factor", Base::Civilian, 0.05),
    (
        "production_speed_infrastructure_factor",
        Base::Civilian,
        0.1,
    ),
    ("production_speed_rail_way_factor", Base::Civilian, 0.05),
    (
        "production_speed_synthetic_refinery_factor",
        Base::Civilian,
        0.03,
    ),
    ("production_speed_air_base_factor", Base::Civilian, 0.02),
    ("production_speed_naval_base_factor", Base::Civilian, 0.02),
    ("production_speed_bunker_factor", Base::Civilian, 0.02),
    (
        "production_speed_coastal_bunker_factor",
        Base::Civilian,
        0.01,
    ),
    (
        "production_speed_radar_station_factor",
        Base::Civilian,
        0.01,
    ),
    (
        "production_speed_anti_air_building_factor",
        Base::Civilian,
        0.01,
    ),
    ("local_resources_factor", Base::Military, 0.3),
    ("research_speed_factor", Base::Slots, 3.0),
    // stability and war support move factory output and the laws they gate
    ("stability_factor", Base::All, 0.2),
    ("war_support_factor", Base::All, 0.05),
    // The army's fighting worth, priced as the military output it replaces: +10% attack does
    // what a tenth more equipment at the front would (a tenth of the military factories for
    // the span), defence, organisation, breakthrough and planning less so; a lower training
    // time or supply use is a gain (negative share). Officer corps spirits, high command and
    // theorists, commander traits and abilities are priced on this one scale.
    ("army_attack_factor", Base::Military, 1.0),
    ("army_defence_factor", Base::Military, 0.8),
    ("army_core_attack_factor", Base::Military, 0.5),
    ("army_core_defence_factor", Base::Military, 0.4),
    ("army_org_factor", Base::Military, 0.5),
    ("army_morale_factor", Base::Military, 0.3),
    ("breakthrough_factor", Base::Military, 0.4),
    ("army_speed_factor", Base::Military, 0.3),
    ("planning_speed", Base::Military, 0.2),
    ("max_planning", Base::Military, 0.5),
    ("land_reinforce_rate", Base::Military, 0.2),
    ("experience_gain_army_factor", Base::Military, 0.1),
    ("experience_gain_army", Base::Military, 0.1),
    ("training_time_factor", Base::Military, -0.2),
    ("supply_consumption_factor", Base::Military, -0.3),
    ("command_power_gain_mult", Base::Military, 0.2),
    // manpower: +1% recruitable population is two fifths more than the 2.5% of a first law
    ("conscription", Base::Military, 10.0),
    ("conscription_factor", Base::Military, 0.3),
];

/// Effects with a weekly rate (their value is the rate times the weeks held).
const WEEKLY: &[(&str, &str)] = &[
    ("stability_weekly", "stability_factor"),
    ("war_support_weekly", "war_support_factor"),
];

/// Keys of a leader trait or idea that are not modifiers.
const NOT_MODIFIERS: &[&str] = &[
    "sprite",
    "random",
    "cost",
    "removal_cost",
    "level",
    "picture",
    "name",
    "allowed_civil_war",
];

/// Block keys inside an effect that are triggers or weights, never effects.
const NOT_EFFECTS: &[&str] = &[
    "limit",
    "ai_will_do",
    "allowed",
    "available",
    "visible",
    "target_trigger",
    "trigger",
    "modifier",
    "tooltip",
    // what the player is shown, or a flag a later script reads: no effect of their own (an
    // `effect_tooltip` lists effects without running them)
    "custom_effect_tooltip",
    "effect_tooltip",
    // an event option's name and the AI's weight; the AI's own strategy
    "name",
    "ai_chance",
    "add_ai_strategy",
    // a temporary variable is the script's own arithmetic (an amount it computes for another
    // effect), never an effect of its own
    "set_temp_variable",
    "add_to_temp_variable",
    "subtract_from_temp_variable",
    "multiply_temp_variable",
    "divide_temp_variable",
    "clamp_temp_variable",
    "round_temp_variable",
    "set_country_flag",
    "clr_country_flag",
    "set_global_flag",
    "set_state_flag",
    "clr_state_flag",
    "log",
];

/// Whether an effect block's key opens a scope or a condition whose effects run (`if`,
/// `every_owned_state`, `random_owned_controlled_state`, a country tag, a state id, ROOT), not an
/// effect of its own (`add_to_variable = { .. }` is an effect this reader does not value).
/// How many states a state scope covers: a state id is one, the capital one, `every_*state`
/// as many as its limit names (`state = N`), else one; None for a scope that is no state's.
fn state_scope(key: &str, block: &[Entry]) -> Option<f64> {
    fn named(block: &[Entry]) -> usize {
        block
            .iter()
            .map(|e| match &e.val {
                Val::Block(b) => named(b),
                _ => usize::from(e.key == "state"),
            })
            .sum()
    }
    if key.bytes().all(|b| b.is_ascii_digit()) || key == "capital_scope" {
        return Some(1.0);
    }
    if ["every_", "random_"].iter().any(|p| key.starts_with(p)) && key.ends_with("state") {
        if key.starts_with("random_") {
            return Some(1.0);
        }
        let n = block
            .iter()
            .find(|e| e.key == "limit")
            .map_or(0, |e| named(e.val.block()));
        return Some(n.max(1) as f64);
    }
    None
}

fn is_scope(key: &str) -> bool {
    matches!(
        key,
        "if" | "else"
            | "else_if"
            | "IF"
            | "ELSE"
            | "ELSE_IF"
            | "hidden_effect"
            | "ROOT"
            | "FROM"
            | "PREV"
            | "THIS"
            | "capital_scope"
            | "owner"
            | "controller"
            | "overlord"
    ) || ["every_", "random_", "all_", "any_"]
        .iter()
        .any(|p| key.starts_with(p) && key != "random_list")
        || key.bytes().all(|b| b.is_ascii_digit())
        || (key.len() == 3
            && key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
}

pub(crate) struct Catalog {
    pub items: HashMap<String, Item>,
}

fn numbers(block: &[Entry]) -> BTreeMap<String, f64> {
    block
        .iter()
        .filter(|e| !NOT_MODIFIERS.contains(&e.key.as_str()))
        .filter_map(|e| Some((e.key.clone(), e.val.scalar()?.trim().parse::<f64>().ok()?)))
        .collect()
}

fn add(map: &mut BTreeMap<String, f64>, key: &str, v: f64) {
    *map.entry(key.to_string()).or_insert(0.0) += v;
}

/// The effects of a scripted effect block into `item`; `ideas` gives an added idea's (and a
/// dynamic modifier's) modifiers.
/// What an effect script refers to: ideas and dynamic modifiers by name, the scripted effects
/// (common/scripted_effects, run by `<name> = yes`) and the variables a dynamic modifier reads
/// (`<modifier> = <variable>`: an `add_to_variable` on it moves that modifier).
pub(crate) struct Lookup<'a> {
    pub ideas: &'a HashMap<String, BTreeMap<String, f64>>,
    pub scripted: HashMap<&'a str, &'a [Entry]>,
    pub vars: HashMap<String, String>,
    /// event id -> its options' effect blocks
    pub events: HashMap<String, Vec<&'a [Entry]>>,
}

/// How deep scripted effects are followed (they call each other).
const SCRIPTED_DEPTH: usize = 4;

fn effects(block: &[Entry], lk: &Lookup, item: &mut Item) {
    effects_at(block, lk, item, 0)
}

fn effects_at(block: &[Entry], lk: &Lookup, item: &mut Item, depth: usize) {
    let ideas = lk.ideas;
    for e in block {
        let key = e.key.as_str();
        let num = e.val.scalar().and_then(|s| s.trim().parse::<f64>().ok());
        match (key, &e.val) {
            ("add_political_power", _) if num.is_some() => {
                add(&mut item.once, "political_power", num.unwrap_or(0.0))
            }
            ("add_stability", _) if num.is_some() => {
                add(&mut item.once, "stability", num.unwrap_or(0.0))
            }
            ("add_war_support", _) if num.is_some() => {
                add(&mut item.once, "war_support", num.unwrap_or(0.0))
            }
            ("add_manpower", _) if num.is_some() => {
                add(&mut item.once, "manpower", num.unwrap_or(0.0))
            }
            ("army_experience" | "navy_experience" | "air_experience", _) if num.is_some() => {
                add(&mut item.once, key, num.unwrap_or(0.0))
            }
            ("add_research_slot", _) if num.is_some() => {
                add(&mut item.once, "research_slot", num.unwrap_or(0.0))
            }
            ("add_ideas", Val::Scalar(idea)) => add_idea(idea, None, ideas, item),
            ("add_ideas", Val::Block(list)) => {
                for i in list.iter().filter(|i| i.op.is_empty()) {
                    add_idea(&i.key, None, ideas, item);
                }
            }
            // an idea removed takes its modifiers away (a malus removed is a gain); a swap is a
            // removal and an addition
            ("remove_ideas", Val::Scalar(idea)) => remove_idea(idea, ideas, item),
            ("remove_ideas", Val::Block(list)) => {
                for i in list.iter().filter(|i| i.op.is_empty()) {
                    remove_idea(&i.key, ideas, item);
                }
            }
            ("swap_ideas", Val::Block(b)) => match (b.text("remove_idea"), b.text("add_idea")) {
                (Some(old), Some(new)) => {
                    remove_idea(old, ideas, item);
                    add_idea(new, b.number("days"), ideas, item);
                }
                _ => item.unread.push("swap_ideas".to_string()),
            },
            // a dynamic modifier (common/dynamic_modifiers) held for its days, else while set;
            // a modifier whose value is a variable reads as no number and stays named
            ("add_dynamic_modifier", Val::Block(b)) => {
                if let Some(m) = b.text("modifier") {
                    add_idea(m, b.number("days"), ideas, item);
                }
            }
            ("add_timed_idea", Val::Block(b)) => {
                if let Some(idea) = b.text("idea") {
                    add_idea(idea, b.number("days"), ideas, item);
                }
            }
            ("add_building_construction" | "add_offsite_building", Val::Block(b)) => {
                if let Some(kind) = b.text("type") {
                    add(
                        &mut item.once,
                        &format!("building:{kind}"),
                        b.number("level").unwrap_or(1.0),
                    );
                }
            }
            ("add_resource", Val::Block(b)) => {
                if let Some(kind) = b.text("type") {
                    add(
                        &mut item.once,
                        &format!("resource:{kind}"),
                        b.number("amount").unwrap_or(0.0),
                    );
                }
            }
            ("add_tech_bonus", Val::Block(b)) => add(
                &mut item.once,
                "research_bonus",
                b.number("bonus").unwrap_or(0.0) * b.number("uses").unwrap_or(1.0),
            ),
            (k, Val::Block(b)) if state_scope(k, b).is_some() => {
                // effects in some states: their modifiers are the states' own (`state:` keys,
                // summed over the states the limit names), their buildings and slots per state
                let n = state_scope(k, b).unwrap_or(1.0);
                let mut sub = Item::default();
                effects_at(b, lk, &mut sub, depth);
                for mut part in sub.parts {
                    part.modifiers = part
                        .modifiers
                        .into_iter()
                        .map(|(m, v)| {
                            (
                                if m.starts_with("state:") {
                                    m
                                } else {
                                    format!("state:{m}")
                                },
                                v * n,
                            )
                        })
                        .collect();
                    item.parts.push(part);
                }
                for (m, v) in sub.once {
                    let per_state = m.starts_with("building:") || m == "state_shared_slots";
                    add(&mut item.once, &m, if per_state { v * n } else { v });
                }
                for u in sub.unread {
                    if !item.unread.contains(&u) {
                        item.unread.push(u);
                    }
                }
            }
            ("add_extra_state_shared_building_slots", _) if num.is_some() => {
                add(&mut item.once, "state_shared_slots", num.unwrap_or(0.0))
            }
            (k, Val::Block(b)) if is_scope(k) => {
                // a scope (a state, every owned state, a country) or a condition: its effects
                // count
                effects_at(b, lk, item, depth)
            }
            // a scripted effect: its body counts (to a bounded depth)
            (k, Val::Scalar(s))
                if s == "yes" && lk.scripted.contains_key(k) && depth < SCRIPTED_DEPTH =>
            {
                effects_at(lk.scripted[k], lk, item, depth + 1)
            }
            // a variable a dynamic modifier reads: the modifier moves while it is held
            ("add_to_variable" | "subtract_from_variable", Val::Block(b))
                if b.iter().any(|v| lk.vars.contains_key(&v.key)) =>
            {
                let sign = if key == "subtract_from_variable" {
                    -1.0
                } else {
                    1.0
                };
                for v in b {
                    if let (Some(m), Some(x)) = (
                        lk.vars.get(&v.key),
                        v.val.scalar().and_then(|s| s.trim().parse::<f64>().ok()),
                    ) {
                        item.parts.push(Part {
                            modifiers: BTreeMap::from([(m.clone(), sign * x)]),
                            days: None,
                        });
                    }
                }
            }
            // an event the pick fires: its options' own effects (the player takes the best by
            // value; the AI's weights are no guide)
            ("country_event" | "news_event", v) if depth < SCRIPTED_DEPTH => {
                let id = match v {
                    Val::Scalar(s) => Some(s.trim().to_string()),
                    Val::Block(b) => b.text("id").map(str::to_string),
                };
                match id.as_ref().and_then(|i| lk.events.get(i)) {
                    Some(options) if !options.is_empty() => {
                        let alts: Vec<Item> = options
                            .iter()
                            .map(|o| {
                                let mut sub = Item::default();
                                effects_at(o, lk, &mut sub, depth + 1);
                                sub
                            })
                            .collect();
                        // an event with one option whose effects are nothing is no effect
                        if alts.iter().any(|a| *a != Item::default()) {
                            item.choices.push(alts);
                        }
                    }
                    _ => {
                        if !item.unread.iter().any(|u| u == key) {
                            item.unread.push(key.to_string());
                        }
                    }
                }
            }
            (k, _) if NOT_EFFECTS.contains(&k) => {}
            (k, _) => {
                if !item.unread.iter().any(|u| u == k) {
                    item.unread.push(k.to_string());
                }
            }
        }
    }
}

fn remove_idea(idea: &str, ideas: &HashMap<String, BTreeMap<String, f64>>, item: &mut Item) {
    match ideas.get(idea) {
        Some(m) => item.parts.push(Part {
            modifiers: m.iter().map(|(k, v)| (k.clone(), -v)).collect(),
            days: None,
        }),
        None => item.unread.push(format!("remove_ideas {idea}")),
    }
}

fn add_idea(
    idea: &str,
    days: Option<f64>,
    ideas: &HashMap<String, BTreeMap<String, f64>>,
    item: &mut Item,
) {
    match ideas.get(idea) {
        Some(m) => item.parts.push(Part {
            modifiers: m.clone(),
            days,
        }),
        None => item.unread.push(format!("add_ideas {idea}")),
    }
}

/// Every dynamic modifier's numeric modifiers (common/dynamic_modifiers: `<key> = { enable ..
/// icon .. <modifier> = <number> }`), added to the idea table: an effect adds them alike.
fn dynamic_of(entries: &[Entry], into: &mut HashMap<String, BTreeMap<String, f64>>) {
    for e in entries {
        let b = e.val.block();
        if b.is_empty() || into.contains_key(&e.key) {
            continue;
        }
        into.insert(e.key.clone(), numbers(b));
    }
}

/// Every idea's modifiers and cost (common/ideas: `ideas = { <category> = { <idea> = {..} } }`).
fn ideas_of(entries: &[Entry]) -> (HashMap<String, BTreeMap<String, f64>>, HashMap<String, f64>) {
    let mut mods = HashMap::new();
    let mut costs = HashMap::new();
    for top in entries.iter().filter(|e| e.key == "ideas") {
        for category in top.val.block() {
            for idea in category.val.block() {
                let b = idea.val.block();
                if b.is_empty() {
                    continue;
                }
                let m = b
                    .find_val("modifier")
                    .map(|v| numbers(v.block()))
                    .unwrap_or_default();
                mods.insert(idea.key.clone(), m);
                if let Some(c) = b.number("cost") {
                    costs.insert(idea.key.clone(), c);
                }
            }
        }
    }
    (mods, costs)
}

/// Every leader trait's modifiers (common/country_leader: `leader_traits = { <trait> = {..} }`).
fn traits_of(entries: &[Entry]) -> HashMap<String, BTreeMap<String, f64>> {
    let mut out = HashMap::new();
    for top in entries.iter().filter(|e| e.key == "leader_traits") {
        for t in top.val.block() {
            let b = t.val.block();
            let mut m = numbers(b);
            if let Some(inner) = b.find_val("modifier") {
                for (k, v) in numbers(inner.block()) {
                    add(&mut m, &k, v);
                }
            }
            out.insert(t.key.clone(), m);
        }
    }
    out
}

/// The catalogue of a content folder; pure over the parsed scripts (see [`load`]).
pub(crate) fn catalog_of(
    decisions: &[Entry],
    ideas: &[Entry],
    characters: &[Entry],
    traits: &[Entry],
    dynamic: &[Entry],
    scripted: &[Entry],
    events: &[Entry],
) -> Catalog {
    let (idea_mods, idea_costs) = ideas_of(ideas);
    let mut effect_mods = idea_mods.clone();
    dynamic_of(dynamic, &mut effect_mods);
    let mut vars: HashMap<String, String> = HashMap::new();
    for d in dynamic {
        for m in d.val.block() {
            if let Some(s) = m.val.scalar() {
                let s = s.trim();
                if s.parse::<f64>().is_err()
                    && !NOT_MODIFIERS.contains(&m.key.as_str())
                    && !["icon", "enable", "remove_trigger", "attacker_modifier"]
                        .contains(&m.key.as_str())
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && s.contains('_')
                {
                    vars.entry(s.to_string()).or_insert_with(|| m.key.clone());
                }
            }
        }
    }
    let mut ev: HashMap<String, Vec<&[Entry]>> = HashMap::new();
    for e in events.iter().filter(|e| e.key.ends_with("_event")) {
        let b = e.val.block();
        if let Some(id) = b.text("id") {
            ev.insert(
                id.to_string(),
                b.iter()
                    .filter(|o| o.key == "option")
                    .map(|o| o.val.block())
                    .collect(),
            );
        }
    }
    let lk = Lookup {
        events: ev,
        ideas: &effect_mods,
        scripted: scripted
            .iter()
            .filter(|e| !e.val.block().is_empty())
            .map(|e| (e.key.as_str(), e.val.block()))
            .collect(),
        vars,
    };
    let trait_mods = traits_of(traits);
    let mut items: HashMap<String, Item> = HashMap::new();
    for (key, m) in &idea_mods {
        items.insert(
            key.clone(),
            Item {
                cost: idea_costs.get(key).copied(),
                parts: vec![Part {
                    modifiers: m.clone(),
                    days: None,
                }],
                ..Item::default()
            },
        );
    }
    // advisers: the character id and the idea token both name the pick
    for top in characters.iter().filter(|e| e.key == "characters") {
        for c in top.val.block() {
            for adv in c.val.block().iter().filter(|e| e.key == "advisor") {
                let b = adv.val.block();
                let mut m = BTreeMap::new();
                let mut unread = Vec::new();
                for t in b.words("traits") {
                    match trait_mods.get(&t) {
                        Some(tm) => {
                            for (k, v) in tm {
                                add(&mut m, k, *v);
                            }
                        }
                        None => unread.push(format!("trait {t}")),
                    }
                }
                if let Some(inner) = b.find_val("modifier") {
                    for (k, v) in numbers(inner.block()) {
                        add(&mut m, &k, v);
                    }
                }
                let item = Item {
                    cost: b.number("cost"),
                    parts: vec![Part {
                        modifiers: m,
                        days: None,
                    }],
                    once: BTreeMap::new(),
                    unread,
                    choices: Vec::new(),
                };
                if let Some(token) = b.text("idea_token") {
                    items.insert(token.to_string(), item.clone());
                }
                items.insert(c.key.clone(), item);
            }
        }
    }
    for category in decisions {
        for d in category.val.block() {
            let b = d.val.block();
            if b.is_empty()
                || (b.find_val("cost").is_none() && b.find_val("complete_effect").is_none())
            {
                continue;
            }
            let mut item = Item {
                cost: b.number("cost"),
                ..Item::default()
            };
            if let Some(m) = b.find_val("modifier") {
                item.parts.push(Part {
                    modifiers: numbers(m.block()),
                    days: b.number("days_remove"),
                });
            }
            for k in ["complete_effect", "remove_effect"] {
                if let Some(e) = b.find_val(k) {
                    effects(e.block(), &lk, &mut item);
                }
            }
            items.insert(d.key.clone(), item);
        }
    }
    // an event's options by their script name (`option:<name>`): an open event's choice is
    // judged by the same value as a decision or an idea
    for options in lk.events.values() {
        for o in options {
            let Some(name) = o.text("name") else { continue };
            let mut item = Item::default();
            effects(o, &lk, &mut item);
            items.insert(format!("option:{name}"), item);
        }
    }
    Catalog { items }
}

/// The catalogue of the running game's content folder (mods included).
pub(crate) fn load(dir: &Path) -> Catalog {
    let p = |sub: &str| crate::script::parse_dir(&dir.join(sub));
    catalog_of(
        &p("common/decisions"),
        &p("common/ideas"),
        &p("common/characters"),
        &p("common/country_leader"),
        &p("common/dynamic_modifiers"),
        &p("common/scripted_effects"),
        &p("events"),
    )
}

/// An item as the read tools list it (`effects` of a decision or an option).
pub(crate) fn item_json(item: &Item) -> Value {
    let mut v = json!({
        "parts": item.parts.iter().map(|p| json!({"modifiers": p.modifiers, "days": p.days})).collect::<Vec<_>>(),
        "once": item.once,
        "unread": item.unread,
    });
    if !item.choices.is_empty() {
        v["choices"] = json!(item
            .choices
            .iter()
            .map(|alts| alts.iter().map(item_json).collect::<Vec<_>>())
            .collect::<Vec<_>>());
    }
    v
}

fn base(ctx: &Ctx, b: Base) -> f64 {
    match b {
        Base::Military => ctx.military,
        Base::Civilian => ctx.civilian,
        Base::All => ctx.military + ctx.civilian,
        Base::Dockyards => ctx.dockyards,
        Base::Slots => ctx.research_slots,
        Base::One => 1.0,
    }
}

/// Factory-years per +1.0 of `key` held a year: the plan's `value.weights` first, else
/// [`WEIGHTS`] scaled by the country; None for a modifier the model does not value.
fn weight(key: &str, ctx: &Ctx, plan: &Value) -> Option<f64> {
    if let Some(w) = plan["value"]["weights"][key].as_f64() {
        return Some(w);
    }
    WEIGHTS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, b, share)| share * base(ctx, *b))
}

/// The effects of a pick (`effects` as [`item_json`] lists it) by name: its modifiers, its
/// one-off effects and the scripted effects the reader does not value (for a record that says
/// what an unpriced pick does).
pub(crate) fn named(effects: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in effects["parts"].as_array().into_iter().flatten() {
        for (k, v) in part["modifiers"].as_object().into_iter().flatten() {
            out.push(match part["days"].as_f64().filter(|d| *d > 0.0) {
                Some(d) => format!("{k} {} for {d:.0} days", v),
                None => format!("{k} {v}"),
            });
        }
    }
    for (k, v) in effects["once"].as_object().into_iter().flatten() {
        out.push(format!("{k} {v}"));
    }
    for u in effects["unread"].as_array().into_iter().flatten() {
        if let Some(u) = u.as_str() {
            out.push(u.to_string());
        }
    }
    out.dedup();
    out
}

/// The value of a pick's effects (`effects` as [`item_json`] lists it) in factory-years, with
/// the terms that make it and the effects it could not value. None when nothing in it is
/// valued (every effect scripted or outside the model): a judgement for the plan or the player.
pub(crate) fn value(
    effects: &Value,
    ctx: &Ctx,
    plan: &Value,
) -> Option<(f64, Vec<String>, Vec<String>)> {
    let mut total = 0.0;
    let mut terms: Vec<(f64, String)> = Vec::new();
    let mut unvalued: Vec<String> = effects["unread"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|u| u.as_str().map(str::to_string))
        .collect();
    let mut any = false;
    for part in effects["parts"].as_array().into_iter().flatten() {
        // no span, or the game's -1 ('days_remove = -1': not removed by a timer), is held for
        // the horizon; a negative span would turn a malus into a gain (p10a 1939.09.24:
        // women_in_the_workforce, stability_factor -0.05 'for -1 days', valued +0.0 and bought
        // for 100 political power)
        let days = part["days"]
            .as_f64()
            .filter(|d| *d > 0.0)
            .unwrap_or(ctx.horizon_days)
            .min(ctx.horizon_days);
        for (k, v) in part["modifiers"].as_object().into_iter().flatten() {
            // a modifier the script gives no number (a custom tooltip whose effect the engine
            // applies) is named, never a silent zero
            let Some(x) = v.as_f64() else {
                unvalued.push(format!(
                    "{k} {} (no number in its script)",
                    v.as_str().unwrap_or("?")
                ));
                continue;
            };
            let weekly = WEEKLY.iter().find(|(w, _)| *w == k.as_str());
            let (key, amount) = match weekly {
                // a weekly rate held for the span is that many weeks of it
                Some((_, as_factor)) => (*as_factor, x * days / 7.0),
                None => (k.as_str(), x),
            };
            let years = if weekly.is_some() {
                // the stability gained stays for the rest of the horizon
                ((ctx.horizon_days - days / 2.0) / 365.0).max(0.0)
            } else {
                days / 365.0
            };
            // a modifier of some states counts for their share of the country's states (the
            // amount is already summed over them)
            let (key, share) = match key.strip_prefix("state:") {
                Some(m) => match ctx.states.filter(|s| *s > 0.0) {
                    Some(s) => (m, 1.0 / s),
                    None => {
                        unvalued.push(format!("{k} {x:+} (the own states are not read)"));
                        continue;
                    }
                },
                None => (key, 1.0),
            };
            // a state modifier is the country one in that state (state_production_speed_* is
            // production_speed_* where it is held)
            let w = weight(key, ctx, plan).or_else(|| {
                (share < 1.0)
                    .then(|| key.strip_prefix("state_"))
                    .flatten()
                    .and_then(|c| weight(c, ctx, plan))
            });
            match w {
                Some(w) => {
                    let t = w * amount * share * years;
                    total += t;
                    any = true;
                    terms.push((t, format!("{k} {x:+} for {days:.0} days")));
                }
                None => unvalued.push(format!("{k} {x:+}")),
            }
        }
    }
    for (k, v) in effects["once"].as_object().into_iter().flatten() {
        let Some(x) = v.as_f64() else { continue };
        let years = ctx.horizon_days / 365.0;
        let t = match k.as_str() {
            "stability" => weight("stability_factor", ctx, plan).map(|w| w * x * years),
            "war_support" => weight("war_support_factor", ctx, plan).map(|w| w * x * years),
            "research_slot" => Some(3.0 * x * years),
            // a building level is a factory (or the infrastructure / slot it opens) for the
            // horizon, less the half year it takes to build
            b if b == "building:industrial_complex" || b == "building:arms_factory" => {
                Some(x * ((ctx.horizon_days - 180.0) / 365.0).max(0.0))
            }
            "building:dockyard" => Some(x * ((ctx.horizon_days - 180.0) / 365.0).max(0.0)),
            // an extra slot is a factory more only where slots bind: the horizon's construction
            // (civilian x output x days / a factory's cost) beyond the free slots
            "state_shared_slots" => ctx.free_slots.map(|free| {
                let need = ctx.civilian * CIV_OUTPUT_PER_DAY * ctx.horizon_days / FACTORY_COST;
                x.min((need - free).max(0.0)) * ((ctx.horizon_days - 180.0) / 365.0).max(0.0)
            }),
            _ => None,
        };
        match t {
            Some(t) => {
                total += t;
                any = true;
                terms.push((t, format!("{k} {x:+}")));
            }
            None => unvalued.push(format!("{k} {x:+}")),
        }
    }
    // an event the pick fires: the best of its options by value (an option with nothing priced
    // counts as zero, its effects named)
    for alts in effects["choices"].as_array().into_iter().flatten() {
        let valued: Vec<(f64, Vec<String>, Vec<String>)> = alts
            .as_array()
            .into_iter()
            .flatten()
            .map(|a| value(a, ctx, plan).unwrap_or_else(|| (0.0, Vec::new(), named(a))))
            .collect();
        if let Some((v, ts, un)) = valued.into_iter().max_by(|a, b| a.0.total_cmp(&b.0)) {
            total += v;
            any = true;
            terms.push((v, format!("its event's best option ({})", ts.join(", "))));
            unvalued.extend(un);
        }
    }
    if !any {
        return None;
    }
    terms.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()));
    let shown = terms
        .into_iter()
        .take(4)
        .map(|(t, s)| format!("{s} ({t:+.1})"))
        .collect();
    Some((total, shown, unvalued))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx {
        Ctx {
            military: 28.0,
            civilian: 35.0,
            dockyards: 10.0,
            research_slots: 4.0,
            horizon_days: 365.0,
            states: None,
            free_slots: None,
        }
    }

    const DECISIONS: &str = r#"
    economy_decisions = {
        improved_worker_conditions = {
            available = { has_stability < 1.0 }
            modifier = { stability_weekly = 0.005 consumer_goods_factor = 0.10 industrial_capacity_factory = -0.1 }
            days_remove = 180
            cost = 100
            complete_effect = { }
        }
        HOL_demand_increased_dutch_trade_with_germany = {
            cost = 10
            days_remove = 20
            remove_effect = { HOL = { add_to_variable = { ger_temp_trade_influence = 2 } } country_event = x.1 }
        }
        GER_build_factories = {
            cost = 50
            complete_effect = {
                random_owned_controlled_state = { limit = { is_core_of = ROOT } add_building_construction = { type = industrial_complex level = 2 instant_build = yes } }
                add_ideas = GER_economy_idea
            }
        }
    }"#;
    const IDEAS: &str = r#"ideas = {
        economy = { free_trade = { cost = 150 modifier = { production_speed_buildings_factor = 0.15 research_speed_factor = 0.05 } } }
        country = { GER_economy_idea = { modifier = { consumer_goods_factor = -0.05 } } }
    }"#;
    const CHARS: &str = r#"characters = { GER_hjalmar_schacht = { advisor = { slot = political_advisor idea_token = hjalmar_schacht cost = 75 traits = { captain_of_industry } } } }"#;
    const TRAITS: &str = r#"leader_traits = { captain_of_industry = { sprite = 10 random = yes production_speed_industrial_complex_factor = 0.1 production_speed_infrastructure_factor = 0.1 ai_will_do = { factor = 1 } } }"#;

    fn cat() -> Catalog {
        let p = crate::script::parse;
        catalog_of(
            &p(DECISIONS),
            &p(IDEAS),
            &p(CHARS),
            &p(TRAITS),
            &[],
            &[],
            &[],
        )
    }

    #[test]
    fn effects_are_read_from_the_decision_idea_and_adviser_scripts() {
        let c = cat();
        let w = &c.items["improved_worker_conditions"];
        assert_eq!(w.cost, Some(100.0));
        assert_eq!(w.parts[0].days, Some(180.0));
        assert_eq!(w.parts[0].modifiers["industrial_capacity_factory"], -0.1);
        let b = &c.items["GER_build_factories"];
        assert_eq!(b.once["building:industrial_complex"], 2.0);
        assert_eq!(b.parts[0].modifiers["consumer_goods_factor"], -0.05);
        let h = &c.items["HOL_demand_increased_dutch_trade_with_germany"];
        assert!(
            h.unread.iter().any(|u| u == "add_to_variable"),
            "{:?}",
            h.unread
        );
        assert!(h.unread.iter().any(|u| u == "country_event"));
        let s = &c.items["hjalmar_schacht"];
        assert_eq!(s.cost, Some(75.0));
        assert_eq!(
            s.parts[0].modifiers["production_speed_industrial_complex_factor"],
            0.1
        );
        assert!(!s.parts[0].modifiers.contains_key("sprite"));
        assert_eq!(c.items["GER_hjalmar_schacht"], *s);
        assert_eq!(c.items["free_trade"].cost, Some(150.0));
    }

    /// A state development decision: it occupies civilian factories while it runs (priced: a
    /// cost) and leaves slots and a dynamic modifier on the states (the dynamic modifier's own
    /// numbers are read; a state-scoped factor and the slots stay named, never guessed).
    #[test]
    fn occupied_factories_are_a_cost_and_dynamic_modifiers_are_read() {
        let dec = crate::script::parse(
            r#"
        cat = {
            dev_north = {
                cost = 50
                days_remove = 30
                modifier = { civilian_factory_use = 3 }
                remove_effect = {
                    every_core_state = {
                        limit = { OR = { state = 1 state = 2 } }
                        add_extra_state_shared_building_slots = 1
                        add_dynamic_modifier = { modifier = labour_drive days = 545 }
                    }
                }
            }
        }"#,
        );
        let dynamic = crate::script::parse(
            r#"
        labour_drive = {
            enable = { always = yes }
            icon = GFX_x
            remove_trigger = { always = no }
            state_production_speed_buildings_factor = 0.1
        }"#,
        );
        let c = catalog_of(&dec, &[], &[], &[], &dynamic, &[], &[]);
        let item = &c.items["dev_north"];
        let json = item_json(item);
        // the states the limit names: two slots, the speed in each of the two states
        assert_eq!(item.once.get("state_shared_slots"), Some(&2.0), "{item:?}");
        let (v, terms, unvalued) = value(&json, &ctx(), &json!({})).unwrap();
        // without the own states read: 3 factories for 30 days only (-3 x 30/365), the rest named
        assert!((v + 3.0 * 30.0 / 365.0).abs() < 1e-9, "{v} {terms:?}");
        assert!(
            unvalued.iter().any(
                |u| u.starts_with("state:state_production_speed_buildings_factor")
                    && u.contains("not read")
            ),
            "{unvalued:?}"
        );
        assert!(
            unvalued.iter().any(|u| u.starts_with("state_shared_slots")),
            "{unvalued:?}"
        );
        // 20 own states with 1 free slot in all: the year's construction (35 x 5 x 365 / 10800 =
        // 5.9 factories) needs the two slots (half a year after building); the speed counts for
        // 2 of 20 states: 0.9 x 35 x 0.2 / 20 for the year
        let rows: Vec<Value> = (0..20)
            .map(|i| json!({"state_id": i, "slots": {"free": if i == 0 { 1 } else { 0 }}}))
            .collect();
        let c2 = ctx().with_states(&rows);
        let (v, terms, unvalued) = value(&json, &c2, &json!({})).unwrap();
        let want = -3.0 * 30.0 / 365.0 + 2.0 * (185.0 / 365.0) + 0.9 * 35.0 * 0.2 / 20.0;
        assert!((v - want).abs() < 1e-9, "{v} {want} {terms:?}");
        assert!(unvalued.is_empty(), "{unvalued:?}");
        // slots to spare: an extra slot is worth nothing, and it is priced (not unvalued)
        let rows: Vec<Value> = (0..20)
            .map(|i| json!({"state_id": i, "slots": {"free": 3}}))
            .collect();
        let (v, _, unvalued) = value(&json, &ctx().with_states(&rows), &json!({})).unwrap();
        assert!(
            (v - (-3.0 * 30.0 / 365.0 + 0.9 * 35.0 * 0.2 / 20.0)).abs() < 1e-9,
            "{v}"
        );
        assert!(unvalued.is_empty(), "{unvalued:?}");
        let names = named(&json);
        assert!(
            names
                .iter()
                .any(|n| n.starts_with("civilian_factory_use 3") && n.ends_with("for 30 days")),
            "{names:?}"
        );
        assert!(
            names.iter().any(|n| n.contains("for 545 days")),
            "{names:?}"
        );
    }

    /// Diagnostic over an installed game (HOI4_GAME_DIR): the effect kinds that keep decisions
    /// unpriced, most frequent first.
    #[test]
    #[ignore]
    fn unpriced_effect_kinds_of_an_installed_game() {
        let Ok(dir) = std::env::var("HOI4_GAME_DIR") else {
            return;
        };
        let c = load(Path::new(&dir));
        let mut count: BTreeMap<String, usize> = BTreeMap::new();
        let mut unpriced = 0;
        for item in c.items.values() {
            if item.unread.is_empty() {
                continue;
            }
            unpriced += 1;
            for u in &item.unread {
                *count
                    .entry(u.split_whitespace().next().unwrap_or("").to_string())
                    .or_default() += 1;
            }
        }
        let mut v: Vec<_> = count.into_iter().collect();
        v.sort_by_key(|a| std::cmp::Reverse(a.1));
        eprintln!(
            "[unpriced] {unpriced} of {} items; kinds: {:?}",
            c.items.len(),
            &v[..v.len().min(40)]
        );
        if let Ok(keys) = std::env::var("HOI4_SHOW") {
            for k in keys.split(',') {
                if let Some(i) = c.items.get(k) {
                    eprintln!("[item] {k}: {}", item_json(i));
                }
            }
        }
    }

    /// A decision whose worth is in the event it fires: the event's options are followed to their
    /// own effects and the best by value counts (the AI's weights are no guide).
    #[test]
    fn an_events_options_are_followed_and_the_best_by_value_counts() {
        let dec = crate::script::parse(
            r#"
        cat = { d_ev = { cost = 25 complete_effect = { country_event = { id = ns.7 days = 3 } subtract_from_variable = { cg_var = 0.05 } } } }"#,
        );
        let dynamic = crate::script::parse(
            r#"m = { enable = { always = yes } consumer_goods_factor = cg_var }"#,
        );
        let events = crate::script::parse(
            r#"
        add_namespace = ns
        country_event = {
            id = ns.7
            option = { name = a ai_chance = { factor = 100 } add_political_power = 50 }
            option = { name = b add_building_construction = { type = arms_factory level = 2 instant_build = yes } }
        }"#,
        );
        let c = catalog_of(&dec, &[], &[], &[], &dynamic, &[], &events);
        let item = &c.items["d_ev"];
        assert!(item.unread.is_empty(), "{item:?}");
        assert_eq!(item.choices.len(), 1);
        let (v, terms, _) = value(&item_json(item), &ctx(), &json!({})).unwrap();
        // the factories option (2 x 185/365), not the AI's favourite; and -0.05 consumer goods
        let want = 2.0 * 185.0 / 365.0 + 63.0 * 0.05;
        assert!((v - want).abs() < 1e-9, "{v} {want} {terms:?}");
        // the open event's options by their script names: the same value judges its choice
        let b = value(&item_json(&c.items["option:b"]), &ctx(), &json!({}))
            .unwrap()
            .0;
        assert!((b - 2.0 * 185.0 / 365.0).abs() < 1e-9, "{b}");
        assert!(c.items.contains_key("option:a"));
    }

    /// Ideas removed and swapped (the panel's anti_democratic_raids and ban_communist_party at
    /// the 1936 and 1939 starts): a removed idea takes its modifiers away, a swap is a removal
    /// and an addition, a temporary variable is the script's arithmetic and no effect.
    #[test]
    fn removed_and_swapped_ideas_are_priced_and_temporary_variables_are_no_effects() {
        let dec = crate::script::parse(
            r#"
        cat = {
            d_swap = { cost = 25 complete_effect = { swap_ideas = { remove_idea = bad add_idea = good } } }
            d_rm = { cost = 25 complete_effect = { set_temp_variable = { t = 0.1 } multiply_temp_variable = { t = 2 } remove_ideas = bad } }
        }"#,
        );
        let ideas = crate::script::parse(
            r#"
        ideas = { country = {
            bad = { modifier = { consumer_goods_factor = 0.1 } }
            good = { modifier = { production_speed_buildings_factor = 0.05 } }
        } }"#,
        );
        let c = catalog_of(&dec, &ideas, &[], &[], &[], &[], &[]);
        let rm = &c.items["d_rm"];
        assert!(rm.unread.is_empty(), "{rm:?}");
        let (v_rm, _, _) = value(&item_json(rm), &ctx(), &json!({})).unwrap();
        assert!(v_rm > 0.0, "a malus removed is a gain: {v_rm}");
        let sw = &c.items["d_swap"];
        assert!(sw.unread.is_empty(), "{sw:?}");
        let (v_sw, _, _) = value(&item_json(sw), &ctx(), &json!({})).unwrap();
        assert!(
            v_sw > v_rm,
            "the swap adds the good idea too: {v_sw} {v_rm}"
        );
    }

    /// A decision whose worth is in a scripted effect that moves the variables a dynamic modifier
    /// reads: the scripted body is followed, the variable is the modifier's, tooltips and flags
    /// are no effects.
    #[test]
    fn scripted_effects_and_the_variables_a_dynamic_modifier_reads_are_priced() {
        let dec = crate::script::parse(
            r#"
        cat = {
            plan_b = {
                cost = 25
                complete_effect = { boost_arms = yes custom_effect_tooltip = x_tt set_country_flag = done
                    effect_tooltip = { add_stability = 0.5 } }
            }
        }"#,
        );
        let dynamic = crate::script::parse(
            r#"
        econ_mod = {
            enable = { always = yes }
            icon = GFX_x
            production_speed_arms_factory_factor = econ_arms_speed
            consumer_goods_factor = econ_cg
        }"#,
        );
        let scripted = crate::script::parse(
            r#"
        boost_arms = {
            add_to_variable = { econ_arms_speed = 0.1 tooltip = arms_tt }
            add_to_variable = { econ_cg = -0.05 }
        }"#,
        );
        let c = catalog_of(&dec, &[], &[], &[], &dynamic, &scripted, &[]);
        let item = &c.items["plan_b"];
        assert!(item.unread.is_empty(), "{item:?}");
        let (v, terms, unvalued) = value(&item_json(item), &ctx(), &json!({})).unwrap();
        // 0.3 x 35 x 0.1 (arms speed) + (-1 x 63) x -0.05 (consumer goods) for the year
        let want = 0.3 * 35.0 * 0.1 + 63.0 * 0.05;
        assert!((v - want).abs() < 1e-9, "{v} {want} {terms:?}");
        assert!(unvalued.is_empty(), "{unvalued:?}");
    }

    #[test]
    fn value_is_output_over_the_effects_span_and_unvalued_effects_are_named() {
        let c = cat();
        let plan = json!({});
        // the worker conditions: -10% output and +10% consumer goods for half a year outweigh
        // the stability gained
        let (v, terms, _) = value(
            &item_json(&c.items["improved_worker_conditions"]),
            &ctx(),
            &plan,
        )
        .unwrap();
        assert!(v < 0.0, "{v} {terms:?}");
        assert!(terms.iter().any(|t| t.contains("consumer_goods_factor")));
        // two factories and lower consumer goods are worth something
        let (v, _, _) = value(&item_json(&c.items["GER_build_factories"]), &ctx(), &plan).unwrap();
        assert!(v > 0.0, "{v}");
        // Schacht's construction speed is worth something
        let (v, _, _) = value(&item_json(&c.items["hjalmar_schacht"]), &ctx(), &plan).unwrap();
        assert!(v > 0.0);
        // influence variables and an event: nothing valued, a judgement
        assert!(value(
            &item_json(&c.items["HOL_demand_increased_dutch_trade_with_germany"]),
            &ctx(),
            &plan
        )
        .is_none());
        // the plan's own weight replaces the model's
        let plan = json!({"value": {"weights": {"industrial_capacity_factory": 0.0,
            "consumer_goods_factor": 0.0}}});
        let (v, _, _) = value(
            &item_json(&c.items["improved_worker_conditions"]),
            &ctx(),
            &plan,
        )
        .unwrap();
        assert!(v > 0.0, "{v}");
    }

    #[test]
    fn p10a_replayed_a_malus_with_the_games_minus_one_days_is_no_gain() {
        // p10a 1939.09.24: women_in_the_workforce read as stability_factor -0.05 'for -1 days'
        // was valued +0.0 (a malus times a negative span) and bought for 100 political power
        let effects = json!({"parts": [{"days": -1.0, "modifiers": {"stability_factor": -0.05}}],
                             "once": {}, "unread": []});
        let (v, terms, _) = value(&effects, &ctx(), &json!({})).unwrap();
        assert!(v < 0.0, "{v} {terms:?}");
        assert!(terms[0].contains("for 365 days"), "{terms:?}");
        // the same malus with no span is held for the horizon too
        let open = json!({"parts": [{"days": null, "modifiers": {"stability_factor": -0.05}}],
                          "once": {}, "unread": []});
        assert_eq!(value(&open, &ctx(), &json!({})).unwrap().0, v);
    }

    /// A consumer goods drain held in a script variable a dynamic modifier reads: two decisions
    /// that lower the variable are priced in factories through it, and the one that buys most
    /// per political power ranks first (the decisions lane takes the best per power it pays).
    #[test]
    fn decisions_that_lower_a_variable_driven_consumer_goods_drain_are_priced_per_power() {
        let dec = crate::script::parse(
            r#"
        cat = {
            cut_small = { cost = 30 complete_effect = { add_to_variable = { drain_cg = -0.05 tooltip = t } } }
            cut_large = { cost = 50 complete_effect = { add_to_variable = { drain_cg = -0.15 } } }
        }"#,
        );
        let dynamic = crate::script::parse(
            r#"
        drain_mod = { enable = { always = yes } custom_modifier_tooltip = drain_tt consumer_goods_factor = drain_cg }"#,
        );
        let c = catalog_of(&dec, &[], &[], &[], &dynamic, &[], &[]);
        let per = |k: &str| {
            let item = &c.items[k];
            let (v, _, _) = value(&item_json(item), &ctx(), &json!({})).unwrap();
            assert!(v > 0.0, "{k} {v}");
            v / item.cost.unwrap()
        };
        // 63 factories x 0.05 a year for 30 power, x 0.15 for 50 power
        assert!((per("cut_small") - 63.0 * 0.05 / 30.0).abs() < 1e-9);
        assert!(per("cut_large") > per("cut_small"));
    }

    #[test]
    fn army_and_manpower_modifiers_are_priced_and_a_tooltip_without_a_number_is_named() {
        // a high command seat (+attack), an officer spirit (planning) and a conscription law were
        // "nothing in its script is valued": they are priced on the one factory-year scale
        let seat = json!({"parts": [{"days": null, "modifiers": {"army_attack_factor": 0.05}}],
                          "once": {}, "unread": []});
        let (v, terms, _) = value(&seat, &ctx(), &json!({})).unwrap();
        assert!(
            v > 0.0 && terms[0].contains("army_attack_factor"),
            "{v} {terms:?}"
        );
        let law = json!({"parts": [{"days": null, "modifiers": {"conscription": 0.01,
                         "training_time_factor": -0.1}}], "once": {}, "unread": []});
        assert!(value(&law, &ctx(), &json!({})).unwrap().0 > 0.0);
        // a custom tooltip: the spirit's effect is not in its script; named, not zero
        let spirit = json!({"parts": [{"days": null, "modifiers": {"custom_modifier_tooltip": "x_tt"}}],
                            "once": {}, "unread": []});
        assert!(value(&spirit, &ctx(), &json!({})).is_none());
        let mixed = json!({"parts": [{"days": null, "modifiers": {"custom_modifier_tooltip": "x_tt",
                           "planning_speed": 0.1}}], "once": {}, "unread": []});
        let (_, _, unvalued) = value(&mixed, &ctx(), &json!({})).unwrap();
        assert!(
            unvalued
                .iter()
                .any(|u| u.contains("x_tt") && u.contains("no number")),
            "{unvalued:?}"
        );
    }
}
