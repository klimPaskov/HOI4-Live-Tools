//! The game's sub-unit, equipment, module, upgrade, technology and doctrine definitions, and a
//! country's start (technologies, doctrines, equipment variants, division templates), read from
//! the effective files. The rules are those of scripts/hoi4facts/divstats.py (its test oracle):
//! a field read with `first` takes the first assignment in its block, a stat table takes the
//! last of each key, and a later definition of the same name replaces an earlier one.
use super::content::File;
use crate::testplan::cw::{Node, V};
use std::collections::{BTreeMap, BTreeSet};

pub const SUMMED: [&str; 5] = [
    "soft_attack",
    "hard_attack",
    "air_attack",
    "defense",
    "breakthrough",
];
pub const STATS: [&str; 10] = [
    "soft_attack",
    "hard_attack",
    "air_attack",
    "defense",
    "breakthrough",
    "ap_attack",
    "armor_value",
    "max_strength",
    "max_organisation",
    "hardness",
];
pub const LOGISTIC: [&str; 6] = [
    "maximum_speed",
    "fuel_consumption",
    "supply_consumption",
    "supply_consumption_factor",
    "fuel_consumption_factor",
    "own_equipment_fuel_consumption_mult",
];

/// A stat table in file order (the last value of each key holds).
pub type Stats = Vec<(String, f64)>;

pub fn stat(s: &Stats, k: &str) -> Option<f64> {
    s.iter().find(|(n, _)| n == k).map(|x| x.1)
}

fn set(s: &mut Stats, k: &str, v: f64) {
    match s.iter_mut().find(|(n, _)| n == k) {
        Some(x) => x.1 = v,
        None => s.push((k.to_string(), v)),
    }
}

fn add(s: &mut Stats, k: &str, v: f64) {
    let old = stat(s, k).unwrap_or(0.0);
    set(s, k, old + v);
}

pub fn num(n: &Node) -> Option<f64> {
    match &n.value {
        V::Str(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// The first `key = ...` assignment of a block.
pub fn first<'a>(nodes: &'a [Node], key: &str) -> Option<&'a Node> {
    nodes.iter().find(|n| n.op.is_some() && n.key == key)
}

fn first_str<'a>(nodes: &'a [Node], key: &str) -> Option<&'a str> {
    first(nodes, key).and_then(Node::str)
}

fn first_num(nodes: &[Node], key: &str) -> Option<f64> {
    first(nodes, key).and_then(num)
}

/// The bare words of a block (`{ a b }`).
pub fn bare(nodes: &[Node]) -> Vec<String> {
    nodes
        .iter()
        .filter(|n| n.op.is_none() && matches!(n.value, V::None))
        .map(|n| n.key.clone())
        .collect()
}

fn stats_of(nodes: &[Node], keys: &[&str]) -> Stats {
    let mut out = Stats::new();
    for n in nodes {
        if n.op.is_some() && keys.contains(&n.key.as_str()) {
            if let Some(x) = num(n) {
                set(&mut out, &n.key, x);
            }
        }
    }
    out
}

fn named_blocks(nodes: &[Node]) -> impl Iterator<Item = (&str, &[Node])> {
    nodes
        .iter()
        .filter(|n| n.op.is_some() && !n.key.is_empty() && n.is_block())
        .map(|n| (n.key.as_str(), n.block()))
}

#[derive(Clone, Debug, Default)]
pub struct Unit {
    pub width: f64,
    pub support: bool,
    pub need: Vec<(String, f64)>,
    pub factors: Stats,
    pub max_strength: f64,
    pub max_organisation: f64,
    pub manpower: f64,
    pub training: f64,
    pub categories: BTreeSet<String>,
    pub logistic: Stats,
    pub transport: Option<String>,
    pub affects_speed: bool,
    /// The sub-unit's `group` (infantry, mobile, armor, support, ...).
    pub group: String,
    /// `active = no`: only a technology's `enable_subunits` makes it available.
    pub inactive: bool,
    /// `allow_in_non_army_hq = no`: an army headquarters' sub-unit, never in an ordinary template.
    pub hq_only: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Equipment {
    pub stats: Stats,
    pub logistic: Stats,
    pub cost: Option<f64>,
    pub archetype: Option<String>,
    pub year: f64,
    pub parent: Option<String>,
    pub is_archetype: bool,
    pub module_mult: Stats,
}

#[derive(Clone, Debug, Default)]
pub struct Module {
    pub add: Stats,
    pub mult: Stats,
    pub cost: f64,
}

/// [(target, factors)]: blocks keyed by a sub-unit or a category with stat factors.
pub type Blocks = Vec<(String, Stats)>;

#[derive(Clone, Debug, Default)]
pub struct Doctrine {
    pub base: Blocks,
    pub rewards: Vec<(String, Blocks)>,
}

/// A designed vehicle of a country's history (`create_equipment_variant`).
#[derive(Clone, Debug, Default)]
pub struct Variant {
    pub kind: String,
    pub modules: Vec<(String, String)>,
    pub upgrades: Vec<(String, f64)>,
}

/// A division template of the history files (`division_template`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileTemplate {
    pub name: String,
    pub file: String,
    pub battalions: Vec<String>,
    pub support: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Data {
    pub units: BTreeMap<String, Unit>,
    pub equipment: BTreeMap<String, Equipment>,
    pub modules: BTreeMap<String, Module>,
    pub upgrades: BTreeMap<String, Module>,
    pub techs: BTreeMap<String, Blocks>,
    pub enables: BTreeMap<String, Vec<String>>,
    /// technology -> the sub-units its `enable_subunits` makes available
    pub enables_units: BTreeMap<String, Vec<String>>,
    pub doctrines: BTreeMap<String, Doctrine>,
}

impl Data {
    /// `units`, `equipment`, `tech`, `doctrine`: the groups' files in load order.
    pub fn load(units: &[File], equipment: &[File], tech: &[File], doctrine: &[File]) -> Data {
        let mut d = Data::default();
        for f in units {
            for top in f.nodes() {
                if top.key != "sub_units" || !top.is_block() {
                    continue;
                }
                for (name, body) in named_blocks(top.block()) {
                    let factors = SUMMED
                        .iter()
                        .chain(["ap_attack", "armor_value"].iter())
                        .filter_map(|s| first_num(body, s).map(|x| (s.to_string(), x)))
                        .collect();
                    let mut need = Stats::new();
                    if let Some(n) = first(body, "need").filter(|n| n.is_block()) {
                        for e in n.block().iter().filter(|e| e.op.is_some()) {
                            set(&mut need, &e.key, num(e).unwrap_or(0.0));
                        }
                    }
                    d.units.insert(
                        name.to_string(),
                        Unit {
                            width: first_num(body, "combat_width").unwrap_or(0.0),
                            support: first_str(body, "group") == Some("support"),
                            need,
                            factors,
                            max_strength: first_num(body, "max_strength").unwrap_or(0.0),
                            max_organisation: first_num(body, "max_organisation").unwrap_or(0.0),
                            manpower: first_num(body, "manpower").unwrap_or(0.0),
                            training: first_num(body, "training_time").unwrap_or(0.0),
                            categories: first(body, "categories")
                                .map(|c| bare(c.block()).into_iter().collect())
                                .unwrap_or_default(),
                            logistic: stats_of(body, &LOGISTIC),
                            transport: first_str(body, "transport").map(str::to_string),
                            affects_speed: first_str(body, "affects_speed") != Some("no"),
                            group: first_str(body, "group").unwrap_or("").to_string(),
                            inactive: first_str(body, "active") == Some("no"),
                            hq_only: first_str(body, "allow_in_non_army_hq") == Some("no"),
                        },
                    );
                }
            }
        }
        for f in equipment {
            let (wrap, is_mod, is_up) = match f.folder {
                "common/units/equipment/modules" => ("equipment_modules", true, false),
                "common/units/equipment/upgrades" => ("upgrades", false, true),
                _ => ("equipments", false, false),
            };
            for top in f.nodes() {
                if top.key != wrap || !top.is_block() {
                    continue;
                }
                for (name, body) in named_blocks(top.block()) {
                    let add_block = first(body, "add_stats").map(Node::block).unwrap_or(&[]);
                    if is_mod {
                        let mult = first(body, "multiply_stats")
                            .map(Node::block)
                            .unwrap_or(&[]);
                        d.modules.insert(
                            name.to_string(),
                            Module {
                                add: stats_of(add_block, &STATS),
                                mult: stats_of(mult, &STATS),
                                cost: first_num(add_block, "build_cost_ic").unwrap_or(0.0),
                            },
                        );
                    } else if is_up {
                        d.upgrades.insert(
                            name.to_string(),
                            Module {
                                add: stats_of(add_block, &STATS),
                                mult: stats_of(body, &STATS),
                                cost: 0.0,
                            },
                        );
                    } else {
                        let mut mm = Stats::new();
                        for n in body
                            .iter()
                            .filter(|n| n.key == "module_add_stats_multiplier" && n.is_block())
                        {
                            for e in n.block() {
                                if let Some(x) = num(e) {
                                    set(&mut mm, &e.key, x);
                                }
                            }
                        }
                        d.equipment.insert(
                            name.to_string(),
                            Equipment {
                                stats: stats_of(body, &STATS),
                                logistic: stats_of(body, &LOGISTIC),
                                cost: first_num(body, "build_cost_ic"),
                                archetype: first_str(body, "archetype").map(str::to_string),
                                year: first_num(body, "year").unwrap_or(0.0),
                                parent: first_str(body, "parent").map(str::to_string),
                                is_archetype: first_str(body, "is_archetype") == Some("yes"),
                                module_mult: mm,
                            },
                        );
                    }
                }
            }
        }
        for f in tech {
            for top in f.nodes() {
                if top.key != "technologies" || !top.is_block() {
                    continue;
                }
                for (name, body) in named_blocks(top.block()) {
                    let blocks = d.unit_blocks(body);
                    d.techs.insert(name.to_string(), blocks);
                    if let Some(en) = first(body, "enable_equipments").filter(|n| n.is_block()) {
                        d.enables.insert(name.to_string(), bare(en.block()));
                    }
                    if let Some(en) = first(body, "enable_subunits").filter(|n| n.is_block()) {
                        d.enables_units.insert(name.to_string(), bare(en.block()));
                    }
                }
            }
        }
        for f in doctrine {
            for top in f.nodes() {
                if top.op.is_none() || top.key.is_empty() || !top.is_block() {
                    continue;
                }
                let body = top.block();
                let mut rewards = Vec::new();
                if let Some(rw) = first(body, "rewards").filter(|n| n.is_block()) {
                    for (rk, rb) in named_blocks(rw.block()) {
                        rewards.push((rk.to_string(), d.unit_blocks(rb)));
                    }
                }
                let base = d.unit_blocks(body);
                d.doctrines
                    .insert(top.key.clone(), Doctrine { base, rewards });
            }
        }
        d
    }

    fn unit_blocks(&self, body: &[Node]) -> Blocks {
        let keys: Vec<&str> = STATS.iter().chain(LOGISTIC.iter()).copied().collect();
        named_blocks(body)
            .filter(|(k, _)| self.units.contains_key(*k) || k.starts_with("category_"))
            .filter_map(|(k, v)| {
                let st = stats_of(v, &keys);
                (!st.is_empty()).then(|| (k.to_string(), st))
            })
            .collect()
    }

    /// The variant, its parents, then its archetype.
    pub fn chain(&self, key: &str) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        let mut k = Some(key);
        while let Some(x) = k {
            let Some((name, e)) = self.equipment.get_key_value(x) else {
                break;
            };
            if out.contains(&name.as_str()) {
                break;
            }
            out.push(name);
            k = e.parent.as_deref();
        }
        if let Some(arch) = self.equipment.get(key).and_then(|e| e.archetype.as_deref()) {
            if let Some((name, _)) = self.equipment.get_key_value(arch) {
                if !out.contains(&name.as_str()) {
                    out.push(name);
                }
            }
        }
        out
    }

    pub fn archetype<'a>(&'a self, key: &'a str) -> &'a str {
        match self.equipment.get(key) {
            Some(e) if e.is_archetype => key,
            Some(e) => e.archetype.as_deref().unwrap_or(key),
            None => key,
        }
    }

    fn merged(&self, key: &str, f: impl Fn(&Equipment) -> &Stats) -> Stats {
        let mut out = Stats::new();
        for k in self.chain(key).iter().rev() {
            for (s, x) in f(&self.equipment[*k]) {
                set(&mut out, s, *x);
            }
        }
        out
    }

    pub fn base_stats(&self, key: &str) -> Stats {
        self.merged(key, |e| &e.stats)
    }
    pub fn base_logistic(&self, key: &str) -> Stats {
        self.merged(key, |e| &e.logistic)
    }
    pub fn cost(&self, key: &str) -> Option<f64> {
        self.chain(key).iter().find_map(|k| self.equipment[*k].cost)
    }

    /// A sub-unit the Division Designer offers with these technologies: active in its file, or
    /// enabled by a held technology's `enable_subunits`.
    pub fn unit_unlocked(&self, unit: &str, techs: &BTreeSet<String>) -> bool {
        self.units.get(unit).is_some_and(|u| {
            !u.inactive
                || techs.iter().any(|t| {
                    self.enables_units
                        .get(t)
                        .is_some_and(|v| v.iter().any(|x| x == unit))
                })
        })
    }

    /// The technologies whose `enable_equipments` name this equipment key.
    pub fn enabling_techs(&self, key: &str) -> Vec<&str> {
        self.enables
            .iter()
            .filter(|(_, v)| v.iter().any(|x| x == key))
            .map(|(t, _)| t.as_str())
            .collect()
    }

    /// The newest variant (by year, then name) of an archetype the technologies enable.
    pub fn newest(&self, archetype: &str, techs: &BTreeSet<String>) -> Option<String> {
        let got: BTreeSet<&str> = techs
            .iter()
            .filter_map(|t| self.enables.get(t))
            .flatten()
            .map(String::as_str)
            .collect();
        let mut best: Option<(&str, f64)> = None;
        for (k, e) in &self.equipment {
            if e.is_archetype || self.archetype(k) != archetype || !got.contains(k.as_str()) {
                continue;
            }
            if best.is_none_or(|b| e.year > b.1) {
                best = Some((k, e.year));
            }
        }
        best.map(|b| b.0.to_string())
    }

    /// A designed vehicle: the chassis, module add_stats (attack scaled by the chassis'
    /// module_add_stats_multiplier), upgrade add_stats x level, then x (1 + summed multiply_stats).
    /// Returns (stats, IC per piece).
    pub fn design_stats(&self, v: &Variant) -> (Stats, Option<f64>) {
        let mut st = self.base_stats(&v.kind);
        let mm = self.merged(&v.kind, |e| &e.module_mult);
        let mut mult = Stats::new();
        let mut cost = self.cost(&v.kind);
        for (_, m) in &v.modules {
            let Some(md) = self.modules.get(m) else {
                continue;
            };
            for (s, x) in &md.add {
                add(&mut st, s, x * (1.0 + stat(&mm, s).unwrap_or(0.0)));
            }
            for (s, x) in &md.mult {
                add(&mut mult, s, *x);
            }
            cost = Some(cost.unwrap_or(0.0) + md.cost);
        }
        for (u, lvl) in &v.upgrades {
            let Some(ud) = self.upgrades.get(u) else {
                continue;
            };
            for (s, x) in &ud.add {
                add(&mut st, s, x * lvl);
            }
            if ud.add.is_empty() {
                for (s, x) in &ud.mult {
                    add(&mut mult, s, x * lvl);
                }
            }
        }
        let out = st
            .into_iter()
            .map(|(s, v)| {
                let m = stat(&mult, &s).unwrap_or(0.0);
                (s, v * (1.0 + m))
            })
            .collect();
        (out, cost)
    }

    /// [(target, factors)] of the technologies and the doctrines (base blocks and the named
    /// rewards, or every reward with `all_rewards`). Technologies in name order.
    pub fn factors(
        &self,
        techs: &BTreeSet<String>,
        doctrines: &[String],
        rewards: &[String],
        all_rewards: bool,
    ) -> Blocks {
        let mut out = Blocks::new();
        for t in techs {
            out.extend(self.techs.get(t).cloned().unwrap_or_default());
        }
        for d in doctrines {
            let Some(dd) = self.doctrines.get(d) else {
                continue;
            };
            out.extend(dd.base.iter().cloned());
            for (r, blocks) in &dd.rewards {
                if all_rewards || rewards.contains(r) {
                    out.extend(blocks.iter().cloned());
                }
            }
        }
        out
    }
}

fn history_files<'a>(files: &'a [File], folder: &str, prefix: &str) -> Vec<&'a File> {
    files
        .iter()
        .filter(|f| f.folder == folder)
        .filter(|f| {
            let base = f.rel.rsplit('/').next().unwrap_or("");
            base.starts_with(prefix)
        })
        .collect()
}

/// (technologies, doctrines, {variant name: design}) of a tag's history file, every dated and DLC
/// block included (an upper bound on what the start gives), as divstats.history_start.
pub fn history_start(
    files: &[File],
    tag: &str,
) -> (BTreeSet<String>, Vec<String>, BTreeMap<String, Variant>) {
    let mut techs = BTreeSet::new();
    let mut docs: Vec<String> = Vec::new();
    let mut variants = BTreeMap::new();
    fn walk(
        items: &[Node],
        techs: &mut BTreeSet<String>,
        docs: &mut Vec<String>,
        variants: &mut BTreeMap<String, Variant>,
    ) {
        for n in items {
            match (n.key.as_str(), &n.value) {
                ("set_technology", V::Block(b)) => {
                    for t in b {
                        if n.op.is_some() && t.op.is_some() && t.str() == Some("1") {
                            techs.insert(t.key.clone());
                        }
                    }
                }
                ("set_grand_doctrine" | "set_sub_doctrine", V::Str(s)) if n.op.is_some() => {
                    if !docs.contains(s) {
                        docs.push(s.clone());
                    }
                }
                ("create_equipment_variant", V::Block(b)) if n.op.is_some() => {
                    let pairs = |k: &str| -> Vec<(String, String)> {
                        first(b, k)
                            .map(|m| {
                                m.block()
                                    .iter()
                                    .filter(|e| e.op.is_some() && !e.key.is_empty())
                                    .map(|e| (e.key.clone(), e.str().unwrap_or("").to_string()))
                                    .collect()
                            })
                            .unwrap_or_default()
                    };
                    variants.insert(
                        first_str(b, "name").unwrap_or("").to_string(),
                        Variant {
                            kind: first_str(b, "type").unwrap_or("").to_string(),
                            modules: pairs("modules"),
                            upgrades: pairs("upgrades")
                                .into_iter()
                                .map(|(k, v)| (k, v.parse().unwrap_or(0.0)))
                                .collect(),
                        },
                    );
                }
                (_, V::Block(b)) => walk(b, techs, docs, variants),
                _ => {}
            }
        }
    }
    for f in history_files(files, "history/countries", &format!("{tag} ")) {
        walk(&f.nodes(), &mut techs, &mut docs, &mut variants);
    }
    (techs, docs, variants)
}

/// The division templates of a tag's history/units files (`TAG_*.txt`), first definition of a
/// name in load order.
pub fn file_templates(files: &[File], tag: &str) -> Vec<FileTemplate> {
    let mut out: Vec<FileTemplate> = Vec::new();
    for f in history_files(files, "history/units", &format!("{tag}_")) {
        for n in f.nodes() {
            if n.key != "division_template" || !n.is_block() {
                continue;
            }
            let b = n.block();
            let Some(name) = first_str(b, "name") else {
                continue;
            };
            if out.iter().any(|t| t.name == name) {
                continue;
            }
            let keys = |k: &str| -> Vec<String> {
                first(b, k)
                    .map(|r| {
                        r.block()
                            .iter()
                            .filter(|e| e.op.is_some() && !e.key.is_empty())
                            .map(|e| e.key.clone())
                            .collect()
                    })
                    .unwrap_or_default()
            };
            out.push(FileTemplate {
                name: name.to_string(),
                file: f.rel.clone(),
                battalions: keys("regiments"),
                support: keys("support"),
            });
        }
    }
    out
}

/// Divisions per template name in a tag's history/units files (`division { division_template = X }`
/// blocks at any depth): the start order of battle any player can read in the install's files.
pub fn oob_counts(files: &[File], tag: &str) -> BTreeMap<String, u64> {
    fn walk(nodes: &[Node], out: &mut BTreeMap<String, u64>) {
        for n in nodes {
            if n.key == "division" && n.is_block() {
                if let Some(t) = first_str(n.block(), "division_template") {
                    *out.entry(t.to_string()).or_default() += 1;
                }
            } else if n.is_block() && n.key != "division_template" {
                walk(n.block(), out);
            }
        }
    }
    let mut out = BTreeMap::new();
    for f in history_files(files, "history/units", &format!("{tag}_")) {
        walk(&f.nodes(), &mut out);
    }
    out
}
