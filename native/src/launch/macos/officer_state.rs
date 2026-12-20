//! `hoi4_officer_corps_state`: the officer corps spirits as values, with no window (a pure read: no input, no lease,
//! never pauses). The spirits are ideas: their categories are the idea slots whose `type` in common/idea_tags is
//! army_spirit, navy_spirit or air_spirit (the slot's `cost` is the price unless the spirit names its own), and the
//! spirits are the entries of those categories in common/ideas, each with what it grants flattened from its script
//! (`modifier` keys bare, other blocks as `block.key`). Taken spirits are the country's active ideas (the political
//! status' idea list, the read hoi4_economy_detail uses) that belong to a spirit category; experience is the doctrine
//! read's (CCountryExperienceStatus). Everything comes from the running install, so a mod's spirits are listed too.
use super::{doctrines, economy_detail, mgmt};
use crate::error::Result;
use crate::platform::Process;
use crate::script::{Block as _, Entry, Val};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};

pub(super) const TOOL: &str = "hoi4_officer_corps_state";

/// Script keys of a spirit that are not what it grants.
const META: &[&str] = &[
    "ledger",
    "available",
    "visible",
    "allowed",
    "ai_will_do",
    "cost",
    "removal_cost",
    "picture",
    "name",
    "allowed_civil_war",
    "cancel",
    "on_add",
    "on_remove",
    "level",
    "traits",
    "do_effect",
    "custom_modifier_tooltip",
];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Spirit {
    pub key: String,
    pub cost: Option<f64>,
    pub modifiers: BTreeMap<String, f64>,
    pub conditional: bool,
    /// the doctrines its `available` trigger asks for when that trigger is nothing but has_doctrine lines (all must
    /// be held); empty otherwise (no trigger, or one this read does not evaluate)
    pub needs_doctrines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Category {
    pub key: String,
    pub branch: &'static str,
    pub cost: Option<f64>,
    pub spirits: Vec<Spirit>,
}

fn branch_of(kind: &str) -> Option<&'static str> {
    match kind {
        "army_spirit" => Some("army"),
        "navy_spirit" => Some("navy"),
        "air_spirit" => Some("air"),
        _ => None,
    }
}

/// What a spirit grants (pure): numbers in its body outside the meta keys; `modifier = { k = v }` as `k`, any other
/// block's numbers as `block.k`; repeated keys add up.
pub(super) fn grants(body: &[Entry]) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for e in body {
        if META.contains(&e.key.as_str()) {
            continue;
        }
        match &e.val {
            Val::Block(b) => {
                for x in b {
                    if META.contains(&x.key.as_str()) {
                        continue;
                    }
                    if let Some(n) = x.val.scalar().and_then(|t| t.parse::<f64>().ok()) {
                        let key = if e.key == "modifier" {
                            x.key.clone()
                        } else {
                            format!("{}.{}", e.key, x.key)
                        };
                        *out.entry(key).or_insert(0.0) += n;
                    }
                }
            }
            v => {
                if let Some(n) = v.scalar().and_then(|t| t.parse::<f64>().ok()) {
                    *out.entry(e.key.clone()).or_insert(0.0) += n;
                }
            }
        }
    }
    out
}

/// The spirit categories and their spirits (pure over the parsed idea_tags and ideas).
pub(super) fn catalog(tags: &[Entry], ideas: &[Entry]) -> Vec<Category> {
    let groups = tags.iter().flat_map(|top| {
        if top.key == "idea_categories" {
            top.val.block().iter().collect::<Vec<_>>()
        } else {
            vec![top]
        }
    });
    let mut cats: Vec<Category> = Vec::new();
    for g in groups {
        let body = g.val.block();
        let Some(branch) = body.text("type").and_then(branch_of) else {
            continue;
        };
        let slot = body.text("slot").unwrap_or(&g.key).to_string();
        cats.push(Category {
            key: slot,
            branch,
            cost: body.number("cost"),
            spirits: Vec::new(),
        });
    }
    let at: HashMap<String, usize> = cats
        .iter()
        .enumerate()
        .map(|(i, c)| (c.key.clone(), i))
        .collect();
    for top in ideas.iter().filter(|e| e.key == "ideas") {
        for category in top.val.block() {
            let Some(&i) = at.get(&category.key) else {
                continue;
            };
            for s in category
                .val
                .block()
                .iter()
                .filter(|e| matches!(e.val, Val::Block(_)))
            {
                let b = s.val.block();
                cats[i].spirits.push(Spirit {
                    key: s.key.clone(),
                    cost: b.number("cost"),
                    modifiers: grants(b),
                    conditional: b.find_val("available").is_some()
                        || b.find_val("visible").is_some(),
                    needs_doctrines: doctrine_needs(b),
                });
            }
        }
    }
    cats
}

/// The doctrines an `available` trigger made only of has_doctrine lines asks for (all of them); empty for no trigger
/// or any other trigger.
pub(super) fn doctrine_needs(body: &[crate::script::Entry]) -> Vec<String> {
    let Some(available) = body.iter().find(|e| e.key == "available") else {
        return Vec::new();
    };
    let lines = available.val.block();
    if lines.is_empty()
        || !lines
            .iter()
            .all(|e| e.key == "has_doctrine" && e.val.scalar().is_some())
    {
        return Vec::new();
    }
    lines
        .iter()
        .filter_map(|e| e.val.scalar().map(str::to_string))
        .collect()
}

/// The spirits of the running install (cached per install).
pub(super) fn spirits(dir: &std::path::Path) -> std::sync::Arc<Vec<Category>> {
    crate::script::cached(dir, "officer_spirits", |d| {
        catalog(
            &crate::script::parse_dir(&d.join("common/idea_tags")),
            &crate::script::parse_dir(&d.join("common/ideas")),
        )
    })
}

/// The names the spirit window shows, by spirit key (cached per install).
pub(super) fn spirit_names(
    dir: &std::path::Path,
    cats: &[Category],
) -> std::sync::Arc<HashMap<String, String>> {
    crate::script::cached(dir, "officer_spirit_names", |d| {
        let keys: std::collections::HashSet<String> = cats
            .iter()
            .flat_map(|c| c.spirits.iter().map(|s| s.key.clone()))
            .collect();
        super::loc::table(d, &keys)
    })
}

/// The answer (pure): per category the taken spirit(s) among the active ideas and every spirit offered.
#[cfg(test)]
pub(super) fn assemble(
    cats: &[Category],
    active: Option<&[String]>,
    xp: Option<[f64; 3]>,
) -> Value {
    assemble_named(cats, active, xp, &HashMap::new())
}

/// As `assemble`, each offered spirit with the name the spirit window shows (`names`: key -> display name from the
/// install's localisation; null when the localisation has none).
pub(super) fn assemble_named(
    cats: &[Category],
    active: Option<&[String]>,
    xp: Option<[f64; 3]>,
    names: &HashMap<String, String>,
) -> Value {
    let rows: Vec<Value> = cats
        .iter()
        .map(|c| {
            let taken: Option<Vec<&str>> = active.map(|a| {
                c.spirits
                    .iter()
                    .filter(|s| a.contains(&s.key))
                    .map(|s| s.key.as_str())
                    .collect()
            });
            json!({"slot": c.key, "branch": c.branch, "taken": taken,
                "offered": c.spirits.iter().map(|s| json!({"spirit": s.key, "name": names.get(&s.key), "cost": s.cost.or(c.cost),
                    "modifiers": s.modifiers.iter().map(|(k, v)| (k.clone(), json!(mgmt::round(*v, 4)))).collect::<Map<String, Value>>(),
                    "conditional": s.conditional, "needs_doctrines": s.needs_doctrines})).collect::<Vec<_>>()})
        })
        .collect();
    json!({
        "experience": xp.map(|x| json!({"army": mgmt::round(x[0], 2), "navy": mgmt::round(x[1], 2), "air": mgmt::round(x[2], 2)})),
        "slots": rows,
        "notes": {
            "cost": "the script price (the spirit's own cost, else its slot's); the country's cost modifiers are not applied",
            "conditional": "the spirit has an available/visible trigger in its script, which is not evaluated here",
            "modifiers": "numbers from the spirit's script: modifier keys bare, other blocks as block.key; custom tooltips carry no number",
            "taken": "null when the active ideas were not readable",
        },
        "observation_paused_game": false,
        "input_authorized": false,
    })
}

pub(super) fn call(process: &dyn Process, args: &Map<String, Value>) -> Result<Value> {
    super::allowed(args, &[])?;
    let dir = mgmt::game_dir(process)?;
    let cats = spirits(&dir);
    // the names the spirit window shows (hoi4_officer_corps picks by either), read once per install
    let names = spirit_names(&dir, &cats);
    let active = economy_detail::active_ideas(process);
    let xp = super::ui::read(process, |r, image| Ok(doctrines::snapshot(r, image)?.xp));
    let mut out = assemble_named(
        &cats,
        active.as_ref().ok().map(Vec::as_slice),
        xp.as_ref().ok().copied(),
        &names,
    );
    if let Err(e) = &active {
        out["taken_reason"] = json!(format!("{}: {}", e.code, e.message));
    }
    if let Err(e) = &xp {
        out["experience_reason"] = json!(format!("{}: {}", e.code, e.message));
    }
    out["source"] = json!("spirits and prices from common/idea_tags and common/ideas; taken from the own active ideas (memory); experience from the doctrine read (memory)");
    Ok(out)
}

pub(super) fn tool() -> Value {
    json!({"name": TOOL, "description": "Read-only, no window, no input, no lease: the officer corps spirits as values. experience (army, navy, air); slots: per spirit slot of the running install (idea_tags type army_spirit / navy_spirit / air_spirit) the branch, the taken spirit keys (the country's active ideas in that slot; null when unreadable) and every offered spirit with its key and the name its window shows (hoi4_officer_corps picks by either), its script cost and its modifiers flattened from its script (modifier keys bare, other blocks as block.key); conditional marks a spirit with an available/visible trigger, which is not evaluated. Cost modifiers of the country are not applied.",
        "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}})
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_spirit_asking_only_for_doctrines_names_them_and_any_other_trigger_names_none() {
        let parse = |t: &str| crate::script::parse(t);
        let only = parse("available = { has_doctrine = grand_battleplan }");
        assert_eq!(
            super::doctrine_needs(&only),
            vec!["grand_battleplan".to_string()]
        );
        let other = parse("available = { has_doctrine = grand_battleplan has_war = yes }");
        assert!(super::doctrine_needs(&other).is_empty());
        assert!(super::doctrine_needs(&parse("cost = 35")).is_empty());
    }

    use super::*;

    #[test]
    fn spirits_come_from_the_spirit_slots_with_their_grants_and_prices() {
        let tags = crate::script::parse(
            "idea_categories = { academy_spirit = { type = army_spirit cost = 20 slot = academy_spirit }
               army_spirit = { type = army_spirit cost = 35 slot = army_spirit }
               economy = { type = law slot = economy } }",
        );
        let ideas = crate::script::parse(
            "ideas = { academy_spirit = {
                 bold = { ledger = army available = { has_military_academy = yes } modifier = { custom_modifier_tooltip = x_tt } }
                 best = { ledger = army modifier = { army_leader_start_level = 2 army_intel_to_others = -5.0 } } }
               army_spirit = { cheap = { cost = 10 modifier = { land_reinforce_rate = 0.02 } } }
               economy = { war_economy = { modifier = { x = 1 } } } }",
        );
        let cats = catalog(&tags, &ideas);
        assert_eq!(cats.len(), 2);
        assert_eq!(cats[0].spirits.len(), 2);
        let v = assemble(
            &cats,
            Some(&["best".to_string(), "war_economy".to_string()]),
            Some([120.0, 10.0, 40.5]),
        );
        assert_eq!(v["experience"]["air"], json!(40.5));
        assert_eq!(v["slots"][0]["taken"], json!(["best"]));
        assert_eq!(v["slots"][0]["offered"][0]["conditional"], true);
        assert_eq!(v["slots"][0]["offered"][0]["modifiers"], json!({}));
        assert_eq!(
            v["slots"][0]["offered"][1]["modifiers"]["army_intel_to_others"],
            json!(-5.0)
        );
        assert_eq!(v["slots"][0]["offered"][1]["cost"], json!(20.0));
        assert_eq!(v["slots"][1]["offered"][0]["cost"], json!(10.0));
        assert_eq!(v["slots"][1]["taken"], json!([]));
        let names: HashMap<String, String> = [("best".to_string(), "Best Officers".to_string())]
            .into_iter()
            .collect();
        let v = assemble_named(&cats, None, None, &names);
        assert_eq!(v["slots"][0]["offered"][1]["name"], json!("Best Officers"));
        assert_eq!(v["slots"][0]["offered"][0]["name"], Value::Null);
        let unread = assemble(&cats, None, None);
        assert_eq!(unread["slots"][0]["taken"], Value::Null);
        assert_eq!(unread["experience"], Value::Null);
    }
}
