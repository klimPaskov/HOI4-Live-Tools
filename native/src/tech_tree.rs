//! Technology prerequisites from the game's own files (common/technologies/*.txt): a tech's
//! `path = { leads_to_tech = X }` makes it a prerequisite of X. Read from the running game's
//! install, so mods with their own trees are covered.
use crate::error::{Error, Result};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Technology -> the techs that lead to it.
pub type Prerequisites = Arc<HashMap<String, Vec<String>>>;

/// Edges (parent, child) of one technology file.
pub fn parse(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current: Option<String> = None;
    let mut prev: Vec<String> = Vec::new();
    // Tokenise: words, '=', '{', '}' (comments to the end of the line removed).
    let mut tokens = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        let mut word = String::new();
        for ch in line.chars() {
            match ch {
                '{' | '}' | '=' => {
                    if !word.is_empty() {
                        tokens.push(std::mem::take(&mut word));
                    }
                    tokens.push(ch.to_string());
                }
                c if c.is_whitespace() => {
                    if !word.is_empty() {
                        tokens.push(std::mem::take(&mut word));
                    }
                }
                c => word.push(c),
            }
        }
        if !word.is_empty() {
            tokens.push(word);
        }
    }
    for (i, t) in tokens.iter().enumerate() {
        match t.as_str() {
            "{" => {
                // `name = {` one level inside `technologies = {` opens a technology.
                if depth == 1 && prev.len() >= 2 && prev[prev.len() - 1] == "=" {
                    current = Some(prev[prev.len() - 2].clone());
                }
                depth += 1;
            }
            "}" => {
                depth -= 1;
                if depth <= 1 {
                    current = None;
                }
            }
            "leads_to_tech" => {
                if let (Some(parent), Some(eq), Some(child)) =
                    (current.as_ref(), tokens.get(i + 1), tokens.get(i + 2))
                {
                    if eq == "=" && child != "{" {
                        out.push((parent.clone(), child.clone()));
                    }
                }
            }
            _ => {}
        }
        prev.push(t.clone());
        if prev.len() > 4 {
            prev.remove(0);
        }
    }
    out
}

/// `start_year` of each technology block (researching before it costs the ahead-of-time penalty).
pub fn parse_years(text: &str) -> Vec<(String, i32)> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current: Option<String> = None;
    let mut last_word = String::new();
    let mut words: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        let spaced = line
            .replace('{', " { ")
            .replace('}', " } ")
            .replace('=', " = ");
        for t in spaced.split_whitespace() {
            match t {
                "{" => {
                    if depth == 1 && words.len() >= 2 && words[words.len() - 1] == "=" {
                        current = Some(words[words.len() - 2].clone());
                    }
                    depth += 1;
                }
                "}" => {
                    depth -= 1;
                    if depth <= 1 {
                        current = None;
                    }
                }
                _ => {
                    if depth == 2
                        && last_word == "="
                        && words.len() >= 2
                        && words[words.len() - 2] == "start_year"
                    {
                        if let (Some(c), Ok(y)) = (current.as_ref(), t.parse::<i32>()) {
                            out.push((c.clone(), y));
                        }
                    }
                }
            }
            last_word = t.to_string();
            words.push(t.to_string());
            if words.len() > 4 {
                words.remove(0);
            }
        }
    }
    out
}

/// `start_year` of every technology in `dir/common/technologies`, cached per install.
/// Technology -> start year.
pub type Years = Arc<HashMap<String, i32>>;
pub fn years(dir: &Path) -> Result<Years> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Years>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().unwrap().get(dir) {
        return Ok(found.clone());
    }
    let entries = std::fs::read_dir(dir.join("common/technologies"))
        .map_err(|_| Error::new("map_data_unavailable", "Technology files unreadable"))?;
    let mut map = HashMap::new();
    for entry in entries.flatten() {
        if let Ok(text) = std::fs::read_to_string(entry.path()) {
            map.extend(parse_years(&text));
        }
    }
    let map = Arc::new(map);
    cache.lock().unwrap().insert(dir.to_path_buf(), map.clone());
    Ok(map)
}

/// Conditions of a technology besides its `path` parents.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    /// `dependencies = { a = 1 }`: all required.
    pub dependencies: Vec<String>,
    /// `XOR = { a b }`: closed once any of them is researched.
    pub xor: Vec<String>,
    /// An `allow` block (special projects, scripted unlocks): not for automatic choice.
    pub gated: bool,
    /// `sub_technologies = { a b }`: the technologies hanging under this one.
    pub subs: Vec<String>,
    /// No `folder` block: the technology sits in no tree screen, so no player can start it (the
    /// game refused such technologies offered as open: 19 of 23 orders in a recorded war bed).
    pub hidden: bool,
}

/// Technology -> the technology it hangs under (`sub_technologies` of the parent).
pub fn sub_parents(metas: &HashMap<String, Meta>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for (parent, m) in metas {
        for s in &m.subs {
            out.insert(s.clone(), parent.clone());
        }
    }
    out
}

/// Meta of each technology block in one file.
pub fn parse_meta(text: &str) -> Vec<(String, Meta)> {
    let mut out: Vec<(String, Meta)> = Vec::new();
    let mut depth = 0i32;
    let mut current: Option<(String, Meta)> = None;
    let mut block: Option<String> = None; // key of the depth-3 block inside a tech
    let mut words: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        let spaced = line
            .replace('{', " { ")
            .replace('}', " } ")
            .replace('=', " = ");
        for t in spaced.split_whitespace() {
            match t {
                "{" => {
                    let key = (words.len() >= 2 && words[words.len() - 1] == "=")
                        .then(|| words[words.len() - 2].clone());
                    if depth == 1 {
                        if let Some(k) = key.clone() {
                            current = Some((
                                k,
                                Meta {
                                    hidden: true,
                                    ..Meta::default()
                                },
                            ));
                        }
                    } else if depth == 2 {
                        block = key.clone();
                        if let (Some(k), Some((_, m))) = (key.as_deref(), current.as_mut()) {
                            if k == "allow" || k == "allow_branch" {
                                m.gated = true;
                            }
                            if k == "folder" {
                                m.hidden = false;
                            }
                        }
                    }
                    depth += 1;
                }
                "}" => {
                    depth -= 1;
                    if depth == 2 {
                        block = None;
                    }
                    if depth == 1 {
                        if let Some(done) = current.take() {
                            out.push(done);
                        }
                    }
                }
                "=" => {}
                word => {
                    if depth == 3 {
                        if let Some((_, m)) = current.as_mut() {
                            match block.as_deref() {
                                Some("dependencies")
                                    if words.last().map(String::as_str) != Some("=") =>
                                {
                                    m.dependencies.push(word.to_string())
                                }
                                Some("XOR") => m.xor.push(word.to_string()),
                                Some("sub_technologies") => m.subs.push(word.to_string()),
                                _ => {}
                            }
                        }
                    }
                }
            }
            words.push(t.to_string());
            if words.len() > 4 {
                words.remove(0);
            }
        }
    }
    out
}

/// Meta of every technology in `dir/common/technologies`, cached per install.
pub type Metas = Arc<HashMap<String, Meta>>;
pub fn metas(dir: &Path) -> Result<Metas> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Metas>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().unwrap().get(dir) {
        return Ok(found.clone());
    }
    let entries = std::fs::read_dir(dir.join("common/technologies"))
        .map_err(|_| Error::new("map_data_unavailable", "Technology files unreadable"))?;
    let mut map = HashMap::new();
    for entry in entries.flatten() {
        if let Ok(text) = std::fs::read_to_string(entry.path()) {
            map.extend(parse_meta(&text));
        }
    }
    let map = Arc::new(map);
    cache.lock().unwrap().insert(dir.to_path_buf(), map.clone());
    Ok(map)
}

/// `startable` plus the technology's own conditions: every dependency done, no exclusive
/// partner done, no scripted `allow` gate.
pub fn eligible(
    prereqs: &HashMap<String, Vec<String>>,
    metas: &HashMap<String, Meta>,
    done: &HashSet<String>,
    tech: &str,
) -> bool {
    startable(prereqs, done, tech)
        && metas.get(tech).is_none_or(|m| {
            !m.gated
                && !m.hidden
                && m.dependencies.iter().all(|d| done.contains(d))
                && !m.xor.iter().any(|x| done.contains(x))
        })
}

/// Prerequisites of every technology in `dir/common/technologies`, cached per install.
pub fn prerequisites(dir: &Path) -> Result<Prerequisites> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Prerequisites>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().unwrap().get(dir) {
        return Ok(found.clone());
    }
    let entries = std::fs::read_dir(dir.join("common/technologies"))
        .map_err(|_| Error::new("map_data_unavailable", "Technology files unreadable"))?;
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for entry in entries.flatten() {
        if let Ok(text) = std::fs::read_to_string(entry.path()) {
            for (parent, child) in parse(&text) {
                map.entry(child).or_default().push(parent);
            }
        }
    }
    let map = Arc::new(map);
    cache.lock().unwrap().insert(dir.to_path_buf(), map.clone());
    Ok(map)
}

/// The game install holding `common/technologies`, from the game executable's path.
pub fn install_dir(exe: &str) -> Option<PathBuf> {
    Path::new(exe)
        .ancestors()
        .find(|d| d.join("common/technologies").is_dir())
        .map(Path::to_path_buf)
}

/// Whether `tech` can be started now: not done and every prerequisite done.
pub fn startable(
    prereqs: &HashMap<String, Vec<String>>,
    done: &HashSet<String>,
    tech: &str,
) -> bool {
    !done.contains(tech)
        && prereqs
            .get(tech)
            .is_none_or(|parents| parents.iter().all(|p| done.contains(p)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sub_technologies_name_their_parent() {
        let metas: HashMap<String, Meta> = parse_meta("technologies = {\n tank = {\n research_cost = 1\n sub_technologies = {\n a_td\n a_art\n }\n }\n}\n").into_iter().collect();
        let parents = sub_parents(&metas);
        assert_eq!(parents.get("a_td").map(String::as_str), Some("tank"));
        assert_eq!(parents.get("a_art").map(String::as_str), Some("tank"));
    }

    #[test]
    fn edges_come_from_paths_inside_technology_blocks() {
        let text = "technologies = {\n  artillery1 = {\n    path = { leads_to_tech = artillery2 # next\n research_cost_coeff = 1 }\n    path = { leads_to_tech = sp_art }\n    folder = { name = land }\n  }\n  artillery2 = { cost = 2 }\n}\n";
        let e = parse(text);
        assert_eq!(
            e,
            vec![
                ("artillery1".into(), "artillery2".into()),
                ("artillery1".into(), "sp_art".into())
            ]
        );
        let mut map = HashMap::new();
        for (p, c) in e {
            map.entry(c).or_insert_with(Vec::new).push(p);
        }
        let mut done = HashSet::new();
        assert!(!startable(&map, &done, "artillery2"));
        assert!(startable(&map, &done, "artillery1"));
        done.insert("artillery1".to_string());
        assert!(startable(&map, &done, "artillery2"));
        assert!(!startable(&map, &done, "artillery1"));
        let years = parse_years("technologies = {\n  a1 = {\n    start_year = 1936\n    path = { leads_to_tech = a2 }\n  }\n  a2 = { start_year = 1939 }\n}\n");
        assert_eq!(years, vec![("a1".into(), 1936), ("a2".into(), 1939)]);
        let metas = parse_meta("technologies = {\n  motor_rockets = {\n    dependencies = { motorised_infantry = 1 }\n    path = { leads_to_tech = x }\n    folder = { name = land }\n  }\n  concentrated = {\n    XOR = { dispersed }\n    folder = { name = land }\n  }\n  jet = {\n    allow = { ROOT = { is_special_project_completed = sp:jet } }\n  }\n  given_by_event = { research_cost = 1 }\n}\n");
        let m: HashMap<String, Meta> = metas.into_iter().collect();
        assert_eq!(
            m["motor_rockets"].dependencies,
            vec!["motorised_infantry".to_string()]
        );
        assert_eq!(m["concentrated"].xor, vec!["dispersed".to_string()]);
        assert!(m["jet"].gated);
        let none = HashMap::new();
        let mut done = HashSet::new();
        assert!(!eligible(&none, &m, &done, "motor_rockets"));
        assert!(!eligible(&none, &m, &done, "jet"));
        assert!(eligible(&none, &m, &done, "concentrated"));
        assert!(m["given_by_event"].hidden && !m["concentrated"].hidden);
        assert!(
            !eligible(&none, &m, &done, "given_by_event"),
            "no folder: no tree screen can start it"
        );
        done.insert("motorised_infantry".to_string());
        done.insert("dispersed".to_string());
        assert!(eligible(&none, &m, &done, "motor_rockets"));
        assert!(!eligible(&none, &m, &done, "concentrated"));
    }
}

/// The script keys of a technology that are not what it grants.
const TECH_META: &[&str] = &[
    "path",
    "research_cost",
    "start_year",
    "folder",
    "ai_will_do",
    "categories",
    "dependencies",
    "xor",
    "allow",
    "allow_branch",
    "show_equipment_icon",
    "sub_technologies",
    "doctrine",
    "desc",
    "show_effect_as_desc",
    "is_special_project_tech",
    "special_project_specialization",
    "ai_research_weights",
    "on_research_complete",
    "on_research_complete_limit",
];

/// What a technology grants and costs, from its script (pure; the read's `details`):
/// `effects` every number outside the meta keys, a nested block's as `block.key` (unit and
/// equipment stats); `enables` the equipment, subunits and buildings it unlocks;
/// `research_cost`, `categories`.
pub(crate) fn detail_of(body: &[crate::script::Entry]) -> serde_json::Value {
    use crate::script::{Block, Val};
    let mut effects = serde_json::Map::new();
    let mut enables: Vec<String> = Vec::new();
    for e in body {
        let key = e.key.as_str();
        if TECH_META.contains(&key) {
            continue;
        }
        match &e.val {
            Val::Block(b) => {
                if key.starts_with("enable_") {
                    let words = body.words(key);
                    if words.is_empty() {
                        enables.extend(b.text("building").map(str::to_string));
                    } else {
                        enables.extend(words);
                    }
                    continue;
                }
                for x in b {
                    if let Some(n) = x.val.scalar().and_then(|t| t.parse::<f64>().ok()) {
                        let k = format!("{key}.{}", x.key);
                        let old = effects.get(&k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                        effects.insert(k, serde_json::json!(old + n));
                    }
                }
            }
            v => {
                if let Some(n) = v.scalar().and_then(|t| t.parse::<f64>().ok()) {
                    let old = effects.get(key).and_then(|v| v.as_f64()).unwrap_or(0.0);
                    effects.insert(key.to_string(), serde_json::json!(old + n));
                }
            }
        }
    }
    serde_json::json!({"effects": effects, "enables": enables,
        "research_cost": body.number("research_cost"), "categories": body.words("categories")})
}

/// Technology -> its detail (see [`detail_of`]), cached per install.
pub type Details = Arc<HashMap<String, serde_json::Value>>;
pub fn details(dir: &Path) -> Result<Details> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Details>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().unwrap().get(dir) {
        return Ok(found.clone());
    }
    let mut map = HashMap::new();
    for e in crate::script::parse_dir(&dir.join("common/technologies")) {
        if e.key != "technologies" {
            continue;
        }
        for t in e.val.block() {
            if matches!(t.val, crate::script::Val::Block(_)) {
                map.insert(t.key.clone(), detail_of(t.val.block()));
            }
        }
    }
    let map = Arc::new(map);
    cache.lock().unwrap().insert(dir.to_path_buf(), map.clone());
    Ok(map)
}

/// The technologies not done that lead to `tech` (its path parents and dependencies, and
/// theirs), `tech` included when not done; nearest first.
pub fn toward(
    prereqs: &HashMap<String, Vec<String>>,
    metas: &HashMap<String, Meta>,
    done: &HashSet<String>,
    tech: &str,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut todo = std::collections::VecDeque::from([tech.to_string()]);
    while let Some(t) = todo.pop_front() {
        if done.contains(&t) || out.contains(&t) || out.len() > 256 {
            continue;
        }
        out.push(t.clone());
        for p in prereqs.get(&t).into_iter().flatten() {
            todo.push_back(p.clone());
        }
        for d in metas
            .get(&t)
            .map(|m| m.dependencies.clone())
            .unwrap_or_default()
        {
            todo.push_back(d);
        }
    }
    out
}

#[cfg(test)]
mod detail_tests {
    use super::*;

    #[test]
    fn a_technology_carries_what_it_grants_and_unlocks() {
        let e = crate::script::parse(
            "technologies = { t1 = { production_factory_max_efficiency_factor = 0.1 \
             infantry = { soft_attack = 0.05 } enable_equipments = { eq_a eq_b } \
             enable_building = { building = radar_station level = 2 } \
             research_cost = 1.5 start_year = 1936 path = { leads_to_tech = t2 } \
             categories = { industry } ai_will_do = { factor = 5 } } }",
        );
        let t = &e[0].val.block()[0];
        let d = detail_of(t.val.block());
        assert_eq!(
            d["effects"]["production_factory_max_efficiency_factor"],
            0.1
        );
        assert_eq!(d["effects"]["infantry.soft_attack"], 0.05);
        assert!(
            d["effects"].get("research_cost").is_none()
                && d["effects"].get("ai_will_do.factor").is_none()
        );
        assert_eq!(
            d["enables"],
            serde_json::json!(["eq_a", "eq_b", "radar_station"])
        );
        assert_eq!(d["research_cost"], 1.5);
        assert_eq!(d["categories"], serde_json::json!(["industry"]));
        let prereqs: HashMap<String, Vec<String>> = [
            ("t3".to_string(), vec!["t2".to_string()]),
            ("t2".to_string(), vec!["t1".to_string()]),
        ]
        .into();
        let done: HashSet<String> = ["t1".to_string()].into();
        assert_eq!(
            toward(&prereqs, &HashMap::new(), &done, "t3"),
            vec!["t3", "t2"]
        );
    }
}
