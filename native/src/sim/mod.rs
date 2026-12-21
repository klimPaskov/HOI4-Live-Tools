//! hoi4_sim: mathematical answers from the LOADED game's and mods' files (sim-1205 DESIGN,
//! build step 1). One tool, `op` chooses the question; this step has `division`: exact division
//! statistics from a template, with the piercing-against-armour check.
//!
//! Boundary rule: the engine (content, defines, units, division) imports nothing of the
//! platform, memory or launch code and takes plain structs. Live reads (our own templates,
//! technologies and doctrines) come through the server's own dispatcher (`Host::call`), so every
//! guard applies, and only for our own country: the sim never reads another country from memory.
//! Constants come from the files at run time; a define the files lack is named
//! (`unknown_define`), never replaced by a typed number.
pub mod battle;
pub mod check;
pub mod combat;
pub mod content;
pub mod defines;
pub mod division;
pub mod observe;
pub mod odds;
pub mod search;
pub mod seen;
pub mod side;
pub mod units;
pub mod versus;

use crate::error::{Error, Result};
use crate::testplan::Host;
use content::{File, Loaded};
use defines::Defines;
use division::{Pick, Weights};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use units::{Data, Variant};

pub const TOOL: &str = "hoi4_sim";
/// The division model's version: part of every record id, changed when the rules change.
pub const MODEL: &str = "division-1";

pub fn tool() -> Value {
    json!({"name": TOOL, "description": "Mathematical answers from the loaded game's and mods' files (no input, no lease, never pauses; constants read from the files at run time, never typed in). op division: exact division statistics of a template: width, HP, organisation, soft/hard/air attack, defence, breakthrough, armour, piercing, hardness, speed, supply, fuel, manpower, training days, IC and equipment need. template: an own template's name (read live with our held equipment, technologies and doctrines), a template of `country`'s history files by name, or {regiments: [[unit,..],..] or {unit: n}, support: [..]}. Battalion = per-piece stats of its needed equipment x (1 + own factor) x (1 + technology/doctrine factors); the division sums, organisation is the mean of every sub-unit, armour and piercing weight the best battalion by the defines NMilitary.ARMOR_VS_AVERAGE / PEN_VS_AVERAGE. versus: \"seen\" (the enemy templates our own battles showed, from their files), {armor, piercing} or {template, country}: the piercing tiers both ways (NMilitary.PIERCING_THRESHOLDS) and, when ours is below full damage, the cheapest fixes the files offer (a support company or battalion our technologies unlock, or the technology of a better gun). op battle: two sides on a terrain hour by hour in expected values (the hit, dice and piercing rules of the 1.20.1 reconstruction, every constant from the defines): the winner and hour, HP, organisation and IC lost, the first hour's damage with its spread, what is not modelled. op check: our own battles (hoi4_battles) predicted at first sight and scored after 6 hours against the damage the game counts, with the model health per mechanic (SUSPECT when 3 of the last 10 miss the band). op search: the template for a stated operation chosen by computation: versus (\"seen\" or {template, country}), terrain (a key or {key: share}: each terrain's own width), role, constraints; every layout of one or two line battalion types our technologies unlock within the designer's columns and rows, support companies added by gain per IC, scored in expected-value battles that fill each terrain's width (R = enemy organisation share lost / ours), the Pareto frontier of frontage IC against R with a record id to cite in a plan row. op records: the run's records (status, kind, mechanic, limit). op side: `country`'s divisions as a player can know them: the templates our own battles showed (SEEN store) or, before any, its history start order of battle weighted by divisions, each with history-start statistics and its basis. The division answer is six lines: result, cost, versus, uncertainty (what is not modelled or needs an experiment), provenance (file-group hashes) and a record id; detail:true adds the numbers.",
        "inputSchema": {"type": "object", "properties": {
            "op": {"type": "string", "enum": ["division", "battle", "check", "records", "search", "side"]},
            "attacker": {"type": "object", "description": "battle: {template (own name or layout; with country: that country's history template), country, n, strength and org (shares, default 1), planning, attack, defence (extra factors, named in the answer)}"},
            "defender": {"type": "object", "description": "battle: as attacker"},
            "terrain": {"type": "string", "description": "battle: a land terrain key of the loaded common/terrain (width, support width, the attacker's attack modifier)"},
            "width": {"type": "number", "description": "battle: the battle width when no terrain is given"},
            "directions": {"type": "integer", "minimum": 1, "maximum": 4},
            "river": {"type": "string", "enum": ["none", "small", "large"]},
            "fort": {"type": "number", "minimum": 0, "maximum": 10},
            "hours": {"type": "integer", "minimum": 1, "maximum": 1440},
            "status": {"type": "string", "description": "records: filter by status"},
            "kind": {"type": "string", "description": "records: prediction, observation, finding"},
            "mechanic": {"type": "string", "description": "records: a mechanic tag prefix, e.g. land.org_damage"},
            "limit": {"type": "integer", "minimum": 1, "maximum": 500},
            "role": {"type": "string", "enum": ["attack", "defend"], "description": "search: our side in the battles (default attack)"},
            "constraints": {"type": "object", "description": "search: {width: [min, max], max_ic (per division), supply_max, units: [allowed line and support sub-units]}"},
            "top": {"type": "integer", "minimum": 1, "maximum": 20, "description": "search: frontier points shown"},
            "incumbent": {"description": "search: the template to beat (own name, or a layout)", "anyOf": [{"type": "string"}, {"type": "object"}]},
            "template": {"description": "own template name, a history template name with country, or {regiments, support}", "anyOf": [
                {"type": "string", "maxLength": 128},
                {"type": "object"}]},
            "country": {"type": "string", "pattern": "^[A-Z][A-Z0-9]{2}$", "description": "a tag: its history start (technologies, doctrines, designs) and its history templates"},
            "countries": {"type": "array", "items": {"type": "string", "pattern": "^[A-Z][A-Z0-9]{2}$"}, "maxItems": 256, "description": "op side only, instead of country: several tags in one call over one battles read; the answer's `sides` holds each tag's answer as op side gives it for that tag alone"},
            "state": {"type": "string", "enum": ["held", "start"], "description": "held: our live technologies, doctrines and equipment (default for an own template); start: the country's history files"},
            "equipment": {"type": "object", "description": "archetype -> equipment key or a history design name (default: the newest variant the technologies enable)"},
            "techs": {"type": "array", "items": {"type": "string"}, "maxItems": 2000, "description": "technologies (replaces the state's)"},
            "doctrines": {"type": "array", "items": {"type": "string"}, "maxItems": 100, "description": "grand and sub doctrines (replaces the state's)"},
            "rewards": {"description": "doctrine mastery rewards: names, or \"all\"", "anyOf": [
                {"type": "array", "items": {"type": "string"}}, {"type": "string", "enum": ["all"]}]},
            "versus": {"description": "\"seen\": the largest armour and piercing of the enemy templates our own battles showed (hoi4_battles, resolved from their history files; FAIR), {armor, piercing} numbers, or {template, country} from the files (in a campaign only these: fair.hidden_intel)", "anyOf": [
                {"type": "string", "enum": ["seen"]}, {"type": "object"}]},
            "game_dir": {"type": "string", "description": "the game folder (default: the running game's)"},
            "mods": {"type": "array", "items": {"type": "string"}, "description": "mod folders in load order (default: the running game's enabled mods)"},
            "detail": {"type": "boolean", "description": "add the full numbers"},
            "record": {"type": "boolean", "description": "append the answer to the run folder's sim/records.jsonl (default true when a run folder exists)"}},
            "required": ["op"], "additionalProperties": false}})
}

fn bad(msg: impl Into<String>) -> Error {
    Error::new("invalid_arguments", msg)
}

/// The parsed files of one set of roots.
pub struct Game {
    pub defines: Defines,
    pub data: Data,
    pub history: Vec<File>,
    /// terrain key -> (combat_width, combat_support_width, the attacker's units.attack)
    pub terrain: BTreeMap<String, (f64, f64, f64)>,
    pub hashes: BTreeMap<&'static str, String>,
    pub label: String,
}

impl Game {
    pub fn load(game: &Path, mods: &[PathBuf]) -> Game {
        let roots = content::roots(game, mods);
        let g = |x: &content::Group| content::load(&roots, x);
        let (def, un, eq, te, doc, hist): (Loaded, Loaded, Loaded, Loaded, Loaded, Loaded) = (
            g(&content::DEFINES),
            g(&content::UNITS),
            g(&content::EQUIPMENT),
            g(&content::TECH),
            g(&content::DOCTRINE),
            g(&content::HISTORY),
        );
        let ter = g(&content::TERRAIN);
        let terrain = terrain_of(&ter.files);
        let defines = Defines::read(def.files.iter().map(|f| (f.rel.as_str(), f.text.as_str())));
        let data = Data::load(&un.files, &eq.files, &te.files, &doc.files);
        let mut hashes = BTreeMap::new();
        for (n, l) in [
            ("defines", &def),
            ("units", &un),
            ("equipment", &eq),
            ("tech", &te),
            ("doctrine", &doc),
            ("history", &hist),
            ("terrain", &ter),
        ] {
            hashes.insert(n, l.hash.clone());
        }
        let name = |p: &Path| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let label = if mods.is_empty() {
            name(game)
        } else {
            format!(
                "{} + {}",
                name(game),
                mods.iter().map(|m| name(m)).collect::<Vec<_>>().join(", ")
            )
        };
        Game {
            defines,
            data,
            history: hist.files,
            terrain,
            hashes,
            label,
        }
    }
}

/// The land terrain categories of `common/terrain` (`categories = { key = { combat_width ..
/// combat_support_width .. units = { attack .. } } }`), later files replacing a key; keys without
/// a combat width (sea, lakes) are left out.
pub fn terrain_of(files: &[File]) -> BTreeMap<String, (f64, f64, f64)> {
    let mut out = BTreeMap::new();
    for f in files {
        for top in f.nodes() {
            if top.key != "categories" || !top.is_block() {
                continue;
            }
            for n in top.block() {
                if n.op.is_none() || n.key.is_empty() || !n.is_block() {
                    continue;
                }
                let b = n.block();
                let num = |k: &str| units::first(b, k).and_then(units::num);
                let Some(w) = num("combat_width").filter(|w| *w > 0.0) else {
                    continue;
                };
                let attack = units::first(b, "units")
                    .filter(|u| u.is_block())
                    .and_then(|u| units::first(u.block(), "attack"))
                    .and_then(units::num)
                    .unwrap_or(0.0);
                out.insert(
                    n.key.clone(),
                    (w, num("combat_support_width").unwrap_or(0.0), attack),
                );
            }
        }
    }
    out
}

static CACHE: Mutex<Option<(String, Arc<Game>)>> = Mutex::new(None);

/// The parsed game for these roots, parsed once per file set (path, size, mtime).
pub fn game_for(game: &Path, mods: &[PathBuf]) -> Arc<Game> {
    let roots = content::roots(game, mods);
    let fp = content::fingerprint(
        &roots,
        &[
            &content::DEFINES,
            &content::UNITS,
            &content::EQUIPMENT,
            &content::TECH,
            &content::DOCTRINE,
            &content::HISTORY,
            &content::TERRAIN,
        ],
    );
    let mut c = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((k, g)) = c.as_ref() {
        if *k == fp {
            return g.clone();
        }
    }
    let g = Arc::new(Game::load(game, mods));
    *c = Some((fp, g.clone()));
    g
}

/// A question in plain terms (what the adapter resolved from the arguments and live reads).
#[derive(Clone, Debug, Default)]
pub struct Question {
    pub name: String,
    pub battalions: Vec<String>,
    pub support: Vec<String>,
    /// archetype -> equipment key or history design name
    pub equipment: BTreeMap<String, String>,
    /// archetype -> live design stats (per piece) and IC
    pub held_designs: BTreeMap<String, (units::Stats, Option<f64>)>,
    pub techs: BTreeSet<String>,
    pub doctrines: Vec<String>,
    pub rewards: Vec<String>,
    pub all_rewards: bool,
    pub country: Option<String>,
    /// where techs, doctrines and equipment came from, for the uncertainty line
    pub sources: Vec<String>,
}

/// The versus side: numbers given, or a resolved template.
#[derive(Clone, Debug)]
pub enum Versus {
    Numbers {
        armor: f64,
        piercing: f64,
        label: String,
    },
    Template(Box<Question>),
    /// the SEEN store resolved from the files
    Seen(versus::Enemy),
}

impl Versus {
    fn enemy(&self, g: &Game) -> Result<versus::Enemy> {
        Ok(match self {
            Versus::Numbers {
                armor,
                piercing,
                label,
            } => versus::Enemy {
                armor: *armor,
                armor_from: label.clone(),
                piercing: *piercing,
                piercing_from: label.clone(),
                unresolved: Vec::new(),
                seen: 0,
            },
            Versus::Template(q) => {
                let (d, _, _) = compute(g, q)?;
                let label = format!("{} ({})", q.name, q.country.as_deref().unwrap_or("files"));
                versus::Enemy {
                    armor: d.armor,
                    armor_from: label.clone(),
                    piercing: d.piercing,
                    piercing_from: label,
                    unresolved: Vec::new(),
                    seen: 0,
                }
            }
            Versus::Seen(e) => e.clone(),
        })
    }
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

/// (battalions, support) of a template object: regiments or columns as [[unit,..],..] or
/// {unit: n}; support and regimental_support as lists ("" is no company).
pub fn layout_of(t: &Value) -> (Vec<String>, Vec<String>) {
    let regs = if t["regiments"].is_null() {
        &t["columns"]
    } else {
        &t["regiments"]
    };
    let mut bats = Vec::new();
    if let Some(m) = regs.as_object() {
        for (k, n) in m {
            bats.extend(std::iter::repeat_n(
                k.clone(),
                n.as_u64().unwrap_or(0) as usize,
            ));
        }
    } else {
        for col in regs.as_array().into_iter().flatten() {
            match col {
                Value::Array(c) => {
                    bats.extend(c.iter().filter_map(|x| x.as_str()).map(String::from))
                }
                Value::String(s) => bats.push(s.clone()),
                _ => {}
            }
        }
    }
    let mut sup = strs(&t["support"]);
    sup.extend(strs(&t["regimental_support"]));
    sup.retain(|s| !s.is_empty());
    bats.retain(|s| !s.is_empty());
    (bats, sup)
}

/// A template_get row's held equipment: file keys stay keys, a design (a variant name the files
/// do not define) brings its live per-piece stats.
fn held_equipment(row: &Value, data: &Data, q: &mut Question) {
    for v in row["equipment_variants"].as_array().into_iter().flatten() {
        let (Some(arch), Some(name)) = (v["archetype"].as_str(), v["variant"].as_str()) else {
            continue;
        };
        if data.equipment.contains_key(name) {
            q.equipment.insert(arch.to_string(), name.to_string());
        } else if let Some(st) = v["per_piece_stats"].as_object() {
            let mut stats = units::Stats::new();
            let mut cost = None;
            for (k, x) in st {
                let Some(x) = x.as_f64() else { continue };
                match k.as_str() {
                    "piercing" => stats.push(("ap_attack".into(), x)),
                    "build_cost_ic" => cost = Some(x),
                    _ => stats.push((k.clone(), x)),
                }
            }
            q.held_designs.insert(arch.to_string(), (stats, cost));
        }
    }
}

/// Our held technologies (hoi4_research, every page) and doctrines (hoi4_doctrines: grand and
/// sub doctrines, and per track the first `unlocked_estimate` rewards in file order).
fn held_research(host: &dyn Host, data: &Data, q: &mut Question) -> Result<()> {
    let mut offset = 0u64;
    loop {
        let r = host.call("hoi4_research", &json!({"offset": offset, "limit": 100}))?;
        for t in r["researched"].as_array().into_iter().flatten() {
            if let Some(id) = t["id"].as_str() {
                q.techs.insert(id.to_string());
            }
        }
        match r["next_offset"].as_u64() {
            Some(n) if n > offset && n < r["researched_count"].as_u64().unwrap_or(0) => offset = n,
            _ => break,
        }
    }
    let d = host.call("hoi4_doctrines", &json!({}))?;
    let mut estimated = false;
    for f in d["folders"].as_array().into_iter().flatten() {
        if let Some(g) = f["grand_doctrine"]["id"].as_str() {
            q.doctrines.push(g.to_string());
        }
        for t in f["tracks"].as_array().into_iter().flatten() {
            let Some(sub) = t["subdoctrine"]["id"].as_str() else {
                continue;
            };
            q.doctrines.push(sub.to_string());
            let n = t["rewards"]["unlocked_estimate"].as_u64().unwrap_or(0) as usize;
            if n > 0 {
                estimated = true;
                if let Some(doc) = data.doctrines.get(sub) {
                    q.rewards
                        .extend(doc.rewards.iter().take(n).map(|r| r.0.clone()));
                }
            }
        }
    }
    q.sources.push(format!(
        "techs held {} (hoi4_research), doctrines held {} (hoi4_doctrines){}",
        q.techs.len(),
        q.doctrines.len(),
        if estimated {
            ", mastery rewards from unlocked_estimate"
        } else {
            ""
        }
    ));
    Ok(())
}

/// The start of a country from its history files.
fn start_of(g: &Game, tag: &str, q: &mut Question) {
    let (techs, docs, _) = units::history_start(&g.history, tag);
    q.techs = techs;
    q.doctrines = docs;
    q.sources.push(format!(
        "techs and doctrines of {tag}'s history files ({} techs, {} doctrines; every dated and DLC block)",
        q.techs.len(),
        q.doctrines.len()
    ));
}

fn resolve(
    host: Option<&dyn Host>,
    g: &Game,
    tpl: &Value,
    args: &Map<String, Value>,
    own: bool,
) -> Result<Question> {
    let mut q = Question {
        country: args
            .get("country")
            .and_then(Value::as_str)
            .map(str::to_string),
        ..Default::default()
    };
    let state = args.get("state").and_then(Value::as_str);
    let mut live_row: Option<Value> = None;
    match tpl {
        Value::String(name) => {
            q.name = name.clone();
            if let Some(tag) = q.country.clone() {
                let t = units::file_templates(&g.history, &tag)
                    .into_iter()
                    .find(|t| t.name == *name)
                    .ok_or_else(|| {
                        Error::new(
                            "template_unknown",
                            format!(
                                "No division template \"{name}\" in {tag}'s history/units files"
                            ),
                        )
                    })?;
                q.battalions = t.battalions;
                q.support = t.support;
                q.sources.push(format!("template from {}", t.file));
            } else {
                let host = host.ok_or_else(|| {
                    Error::new("capability_unavailable", "an own template by name needs the running game; give country for a history template, or the layout")
                })?;
                let r = host.call("hoi4_template_get", &json!({"template": name}))?;
                let row = r["templates"]
                    .as_array()
                    .and_then(|a| a.iter().find(|t| t["template"] == json!(name)))
                    .cloned()
                    .ok_or_else(|| {
                        Error::new("template_unknown", format!("No own template \"{name}\""))
                    })?;
                (q.battalions, q.support) = layout_of(&row);
                q.sources
                    .push("template read live (hoi4_template_get)".into());
                live_row = Some(row);
            }
        }
        Value::Object(o) => {
            q.name = o
                .get("name")
                .or(o.get("template"))
                .and_then(Value::as_str)
                .unwrap_or("template")
                .to_string();
            (q.battalions, q.support) = layout_of(tpl);
            if o.contains_key("equipment_variants") {
                live_row = Some(tpl.clone());
            }
        }
        _ => return Err(bad("template must be a name or {regiments, support}")),
    }
    if q.battalions.is_empty() && q.support.is_empty() {
        return Err(bad("the template has no battalions"));
    }
    let held = own
        && state != Some("start")
        && host.is_some()
        && (live_row.is_some() || state == Some("held"));
    if let Some(row) = live_row.as_ref().filter(|_| own) {
        held_equipment(row, &g.data, &mut q);
    }
    if held {
        held_research(host.unwrap(), &g.data, &mut q)?;
    } else if let Some(tag) = q.country.clone() {
        start_of(g, &tag, &mut q);
    }
    if own {
        if let Some(t) = args.get("techs") {
            q.techs = strs(t).into_iter().collect();
            q.sources.push(format!("techs given ({})", q.techs.len()));
        }
        if let Some(d) = args.get("doctrines") {
            q.doctrines = strs(d);
            q.sources
                .push(format!("doctrines given ({})", q.doctrines.len()));
        }
        match args.get("rewards") {
            Some(Value::String(s)) if s == "all" => q.all_rewards = true,
            Some(v) => q.rewards = strs(v),
            None => {}
        }
        for (k, v) in args
            .get("equipment")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            if let Some(v) = v.as_str() {
                q.equipment.insert(k.clone(), v.to_string());
                q.held_designs.remove(k);
            }
        }
    }
    if q.techs.is_empty() && q.doctrines.is_empty() && !held {
        q.sources
            .push("no technologies or doctrines (give country, techs or doctrines)".into());
    }
    Ok(q)
}

/// The engine: a resolved question's division on the files. Pure.
pub fn compute(
    g: &Game,
    q: &Question,
) -> Result<(division::Division, Vec<division::Row>, Vec<String>)> {
    let mut notes = Vec::new();
    let mut eq: BTreeMap<String, Pick> = BTreeMap::new();
    let variants: BTreeMap<String, Variant> = q
        .country
        .as_deref()
        .map(|t| units::history_start(&g.history, t).2)
        .unwrap_or_default();
    for (arch, k) in &q.equipment {
        if g.data.equipment.contains_key(k) {
            eq.insert(arch.clone(), Pick::Key(k.clone()));
        } else if let Some(v) = variants.get(k) {
            let (stats, cost) = g.data.design_stats(v);
            eq.insert(arch.clone(), Pick::Design { stats, cost });
        } else {
            return Err(bad(format!(
                "equipment {arch}={k}: no such equipment or {} design",
                q.country.as_deref().unwrap_or("history")
            )));
        }
    }
    for (arch, (stats, cost)) in &q.held_designs {
        eq.insert(
            arch.clone(),
            Pick::Design {
                stats: stats.clone(),
                cost: *cost,
            },
        );
    }
    // the rest: the newest variant the technologies enable, else the archetype itself
    let mut defaulted = Vec::new();
    for b in q.battalions.iter().chain(q.support.iter()) {
        let Some(u) = g.data.units.get(b) else {
            continue;
        };
        for (need, _) in &u.need {
            let arch = g.data.archetype(need).to_string();
            if eq.contains_key(&arch) || eq.contains_key(need) {
                continue;
            }
            let pick = g
                .data
                .newest(&arch, &q.techs)
                .unwrap_or_else(|| need.clone());
            defaulted.push(format!("{arch}={pick}"));
            eq.insert(arch, Pick::Key(pick));
        }
    }
    if !defaulted.is_empty() {
        notes.push(format!(
            "equipment defaulted to the newest the techs enable: {}",
            defaulted.join(" ")
        ));
    }
    let mods = g
        .data
        .factors(&q.techs, &q.doctrines, &q.rewards, q.all_rewards);
    let w = weights(&g.defines);
    let ww = Weights {
        armour: w.0.unwrap_or(f64::NAN),
        piercing: w.1.unwrap_or(f64::NAN),
    };
    let (d, rows) = division::division(&g.data, &q.battalions, &q.support, &eq, &mods, ww)
        .map_err(|u| {
            Error::new(
                "unit_unknown",
                format!("No sub-unit \"{u}\" in the loaded common/units"),
            )
        })?;
    Ok((d, rows, notes))
}

pub const ARMOR_DEFINE: &str = "NMilitary.ARMOR_VS_AVERAGE";
pub const PEN_DEFINE: &str = "NMilitary.PEN_VS_AVERAGE";
pub const THRESHOLDS: &str = "NMilitary.PIERCING_THRESHOLDS";
pub const DAMAGE: &str = "NMilitary.PIERCING_THRESHOLD_DAMAGE_VALUES";

fn weights(d: &Defines) -> (Option<f64>, Option<f64>) {
    (d.num(ARMOR_DEFINE), d.num(PEN_DEFINE))
}

fn fmt(x: f64) -> String {
    if x.is_nan() {
        "unknown".into()
    } else {
        let s = format!("{x:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn thousands(x: f64) -> String {
    let n = x.round() as i64;
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

pub fn stats_json(d: &division::Division) -> Value {
    let n = |x: f64| if x.is_nan() { Value::Null } else { json!(x) };
    json!({"width": d.width, "hp": d.hp, "organisation": d.organisation,
        "soft_attack": d.soft_attack, "hard_attack": d.hard_attack, "air_attack": d.air_attack,
        "defense": d.defense, "breakthrough": d.breakthrough, "armor": n(d.armor), "piercing": n(d.piercing),
        "hardness": d.hardness, "speed": d.speed, "supply": d.supply, "fuel": d.fuel,
        "manpower": d.manpower, "training_days": d.training_days, "ic": d.ic,
        "equipment_need": d.equipment_need, "ic_unknown_for": d.unknown_ic})
}

/// The six-line answer; the same question on the same files gives the same bytes.
pub fn answer(g: &Game, q: &Question, versus: Option<&Versus>, detail: bool) -> Result<Value> {
    let (d, rows, notes) = compute(g, q)?;
    let result = format!(
        "w{} hp{} org{} sa{} ha{} def{} brk{} aa{} armour {} pierce {} hard {} | speed {} supply {} fuel {}",
        fmt(d.width), fmt(d.hp), fmt(d.organisation), fmt(d.soft_attack), fmt(d.hard_attack),
        fmt(d.defense), fmt(d.breakthrough), fmt(d.air_attack), fmt(d.armor), fmt(d.piercing),
        fmt(d.hardness), fmt(d.speed), fmt(d.supply), fmt(d.fuel)
    );
    let need: Vec<String> = d
        .equipment_need
        .iter()
        .map(|(k, v)| format!("{k} {}", fmt(*v)))
        .collect();
    let cost = format!(
        "IC {}/div{}, manpower {}, train {} d; need {}",
        fmt(d.ic),
        if d.unknown_ic.is_empty() {
            String::new()
        } else {
            format!(" (no build_cost_ic: {})", d.unknown_ic.join(", "))
        },
        thousands(d.manpower),
        fmt(d.training_days),
        need.join(", ")
    );
    let (aw, pw) = weights(&g.defines);
    let mut unc: Vec<String> = Vec::new();
    unc.push("sums exact from the files".into());
    match (aw, pw) {
        (Some(a), Some(p)) => unc.push(format!(
            "armour {}xbest+{}xmean of line battalions, piercing {}xbest+{}xmean of all ({} and {} from {}); members needs_experiment E15",
            fmt(a), fmt(1.0 - a), fmt(p), fmt(1.0 - p), ARMOR_DEFINE, PEN_DEFINE,
            g.defines.source(ARMOR_DEFINE).unwrap_or("?")
        )),
        _ => unc.push(format!(
            "unknown_define {}: armour and piercing not computed",
            [(ARMOR_DEFINE, aw), (PEN_DEFINE, pw)].iter().filter(|x| x.1.is_none()).map(|x| x.0).collect::<Vec<_>>().join(", ")
        )),
    }
    unc.extend(q.sources.iter().cloned());
    unc.extend(notes);
    unc.push(
        "not read: national spirits, MIOs, country modifiers, experience, understrength (fill 1.0)"
            .into(),
    );
    let mut out = Map::new();
    out.insert("op".into(), json!("division"));
    out.insert("template".into(), json!(q.name));
    out.insert("result".into(), json!(result));
    out.insert("cost".into(), json!(cost));
    let mut vdetail = Value::Null;
    if let Some(v) = versus {
        let (line, det) = versus::check(g, q, &d, &v.enemy(g)?)?;
        out.insert("versus".into(), json!(line));
        vdetail = det;
    }
    out.insert("uncertainty".into(), json!(unc.join("; ")));
    out.insert("provenance".into(), json!(provenance(g, MODEL)));
    // the record id: the canonical question, the file groups and the model
    let mut h = Sha256::new();
    h.update(MODEL.as_bytes());
    h.update(
        serde_json::to_string(&canonical(q))
            .unwrap_or_default()
            .as_bytes(),
    );
    if let Some(v) = versus {
        h.update(format!("{v:?}").as_bytes());
    }
    for (k, x) in &g.hashes {
        h.update(k.as_bytes());
        h.update(x.as_bytes());
    }
    out.insert(
        "record".into(),
        json!(format!("d-{}", &content::hex(&h.finalize())[..12])),
    );
    if detail {
        let mut st = stats_json(&d);
        st["battalions"] = json!(rows
            .iter()
            .map(|r| json!({"unit": r.unit, "equipment": r.equipment,
            "stats": r.stats, "hp": r.max_strength, "organisation": r.max_organisation}))
            .collect::<Vec<_>>());
        st["techs"] = json!(q.techs.len());
        st["doctrines"] = json!(q.doctrines);
        if !vdetail.is_null() {
            st["versus"] = vdetail;
        }
        out.insert("stats".into(), st);
    }
    Ok(Value::Object(out))
}

/// The provenance line: the model, the files and the group hashes.
pub fn provenance(g: &Game, model: &str) -> String {
    let hashes: Vec<String> = g
        .hashes
        .iter()
        .map(|(k, h)| format!("{k} {}", &h[..8]))
        .collect();
    format!("model {model} | files {} | {}", g.label, hashes.join(" "))
}

fn canonical(q: &Question) -> Value {
    json!({"name": q.name, "battalions": q.battalions, "support": q.support, "equipment": q.equipment,
        "held_designs": q.held_designs.iter().map(|(k, v)| (k.clone(), format!("{v:?}"))).collect::<BTreeMap<_, _>>(),
        "techs": q.techs, "doctrines": q.doctrines, "rewards": q.rewards, "all_rewards": q.all_rewards,
        "country": q.country})
}

fn folders(host: &dyn Host, args: &Map<String, Value>) -> Result<(PathBuf, Vec<PathBuf>)> {
    let content = host.content();
    let game = args
        .get("game_dir")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| content.as_ref().map(|c| c.0.clone()))
        .ok_or_else(|| {
            Error::new(
                "capability_unavailable",
                "No game folder: give game_dir, or run the game",
            )
        })?;
    let mods = match args.get("mods") {
        Some(m) => strs(m).into_iter().map(PathBuf::from).collect(),
        None if args.contains_key("game_dir") => Vec::new(),
        None => content
            .map(|c| c.1.into_iter().map(|m| m.1).collect())
            .unwrap_or_default(),
    };
    if !game.join("common").is_dir() {
        return Err(Error::new(
            "capability_unavailable",
            format!("{} has no common/ folder", game.display()),
        ));
    }
    Ok((game, mods))
}

pub fn call(host: &dyn Host, args: &Map<String, Value>) -> Result<Value> {
    let known = [
        "op",
        "template",
        "country",
        "countries",
        "state",
        "equipment",
        "techs",
        "doctrines",
        "rewards",
        "versus",
        "game_dir",
        "mods",
        "detail",
        "record",
        "attacker",
        "defender",
        "terrain",
        "width",
        "directions",
        "river",
        "fort",
        "hours",
        "status",
        "kind",
        "mechanic",
        "limit",
        "role",
        "constraints",
        "top",
        "incumbent",
    ];
    if let Some(k) = args.keys().find(|k| !known.contains(&k.as_str())) {
        return Err(bad(format!("hoi4_sim does not take {k}")));
    }
    let op = args.get("op").and_then(Value::as_str);
    match op {
        Some("division" | "battle" | "check" | "records" | "search" | "side") => {}
        Some(o) => {
            return Err(bad(format!(
            "hoi4_sim op {o} is not built yet; ops: division, battle, check, records, search, side"
        )))
        }
        None => return Err(bad("op required")),
    }
    if op == Some("records") {
        return check::records(host, args);
    }
    if op == Some("side") {
        // several countries in one call: one folder lookup, one battles read and one store write for all of
        // them (the per-call cost, not the answer, dominated a war hour that asked every foe at once)
        let tags = side::tags_of(args).map_err(bad)?;
        let (game, mods) = folders(host, args)?;
        let g = game_for(&game, &mods);
        let store = observe_seen(host)?;
        return Ok(match tags {
            side::Tags::One(tag) => side::answer(&g, &tag, &store),
            side::Tags::Many(tags) => side::answers(&g, &tags, &store),
        });
    }
    if op == Some("search") {
        let (game, mods) = folders(host, args)?;
        let g = game_for(&game, &mods);
        let live = host.content().is_some() && !args.contains_key("game_dir");
        return search::call(host, &g, args, live);
    }
    if op == Some("battle") && (args.get("attacker").is_none() || args.get("defender").is_none()) {
        return Err(bad("battle needs attacker and defender"));
    }
    if op == Some("battle") || op == Some("check") {
        let (game, mods) = folders(host, args)?;
        let g = game_for(&game, &mods);
        let live = host.content().is_some() && !args.contains_key("game_dir");
        let out = if op == Some("check") {
            check::call(host, &g)?
        } else {
            battle::call(host, &g, args, live)?
        };
        if op == Some("battle") && args.get("record").and_then(Value::as_bool).unwrap_or(true) {
            if let Some(dir) = host.run_dir() {
                check::append_record(
                    &dir,
                    &json!({"id": out["record"], "kind": "prediction",
                    "mechanic": ["land.org_damage", "land.str_damage"], "status": "predicted",
                    "label": "reconstructed_re", "statement": out["result"], "prediction": out["rates"],
                    "provenance": {"model": battle::MODEL, "groups": g.hashes, "files": g.label,
                        "mode": if host.campaign() { "campaign" } else { "testing" }},
                    "evidence": [out["losses"], out["uncertainty"]]}),
                );
            }
        }
        return Ok(out);
    }
    let tpl = args
        .get("template")
        .ok_or_else(|| bad("template required"))?;
    let (game, mods) = folders(host, args)?;
    let g = game_for(&game, &mods);
    let live = host.content().is_some() && !args.contains_key("game_dir");
    let q = resolve(live.then_some(host), &g, tpl, args, true)?;
    let versus = match args.get("versus") {
        None => None,
        Some(Value::String(s)) if s == "seen" => {
            let store = observe_seen(host)?;
            let e = versus::from_seen(&g, &store).ok_or_else(|| {
                Error::new(
                    "nothing_seen",
                    format!(
                        "versus seen: no enemy template of our battles resolves from the files ({} seen{})",
                        store.len(),
                        if store.is_empty() {
                            String::new()
                        } else {
                            format!(
                                ": {}",
                                store
                                    .keys()
                                    .map(|(t, n)| format!("{t}/{n}"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        }
                    ),
                )
            })?;
            Some(Versus::Seen(e))
        }
        Some(v) if v["armor"].is_number() || v["piercing"].is_number() => Some(Versus::Numbers {
            armor: v["armor"].as_f64().unwrap_or(0.0),
            piercing: v["piercing"].as_f64().unwrap_or(0.0),
            label: "given".into(),
        }),
        Some(v) if !v["template"].is_null() => {
            let mut a = Map::new();
            if let Some(c) = v.get("country") {
                a.insert("country".into(), c.clone());
            }
            a.insert("state".into(), json!("start"));
            match resolve(None, &g, &v["template"], &a, false) {
                Ok(q) => Some(Versus::Template(Box::new(q))),
                // DESIGN 7: in a campaign an enemy template comes only from the public files or
                // the SEEN store; a name in neither is hidden intelligence
                Err(e) if e.code == "template_unknown" && host.campaign() => {
                    return Err(Error::new(
                        "fair_rule_refused",
                        format!(
                            "fair.hidden_intel: in a campaign an enemy template comes only from its history files or from our battles (versus \"seen\"); {} (no template is read from another country's memory)",
                            e.message
                        ),
                    ))
                }
                Err(e) => return Err(e),
            }
        }
        Some(_) => {
            return Err(bad(
                "versus takes \"seen\", {armor, piercing} or {template, country}",
            ))
        }
    };
    let detail = args.get("detail").and_then(Value::as_bool).unwrap_or(false);
    let out = answer(&g, &q, versus.as_ref(), detail)?;
    if args.get("record").and_then(Value::as_bool).unwrap_or(true) {
        if let Some(dir) = host.run_dir() {
            record(&dir, &g, &out);
        }
    }
    Ok(out)
}

/// The SEEN store of this run, updated from a `hoi4_battles` read of OUR battles (never `all`
/// or `country`: FAIR) when the game runs; kept in RUN/sim/seen.json.
fn observe_seen(host: &dyn Host) -> Result<seen::Store> {
    let run = host.run_dir();
    let mut store = run.as_deref().map(seen::load).unwrap_or_default();
    if host.content().is_some() {
        if let Ok(read) = host.call("hoi4_battles", &json!({"divisions": true})) {
            seen::observe(&mut store, &read);
            if let Some(r) = run.as_deref() {
                seen::save(r, &store);
            }
        }
    }
    Ok(store)
}

/// The record envelope shared with learned/lessons (id, statement, evidence), appended to
/// RUN/sim/records.jsonl; an id already there is not written again.
fn record(run: &Path, g: &Game, out: &Value) {
    let dir = run.join("sim");
    let path = dir.join("records.jsonl");
    let id = out["record"].as_str().unwrap_or("");
    if std::fs::read_to_string(&path).is_ok_and(|t| t.contains(&format!("\"id\":\"{id}\""))) {
        return;
    }
    let rec = json!({"id": id, "kind": "finding", "mechanic": ["division.stats"], "status": "predicted",
        "label": "files", "statement": format!("{}: {}", out["template"].as_str().unwrap_or(""), out["result"].as_str().unwrap_or("")),
        "provenance": {"model": MODEL, "groups": g.hashes, "files": g.label},
        "evidence": [out["cost"], out["uncertainty"]]});
    if std::fs::create_dir_all(&dir).is_ok() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = writeln!(f, "{rec}");
        }
    }
}

#[cfg(test)]
mod tests;
