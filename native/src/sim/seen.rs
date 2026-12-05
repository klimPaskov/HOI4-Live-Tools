//! The SEEN store (DESIGN section 7): the enemy divisions our OWN battles have shown, as the
//! battle screen shows them (country and template name), with the battle, its hour and terrain.
//! It is fed only from a `hoi4_battles` read of the player's battles (never `all` or another
//! country), so in a FAIR campaign it holds nothing a human player has not seen. A seen template
//! is resolved to numbers only from the public files (the country's history templates at its
//! history start); a name the files lack stays `unresolved`, never read from memory.
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// One enemy template seen in our battles.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub tag: String,
    pub template: String,
    /// divisions of it counted in the read that saw it most
    pub divisions: u64,
    pub first_battle: i64,
    pub last_battle: i64,
    pub first_seen: String,
    pub last_seen: String,
    pub terrain: String,
    pub battles: u64,
}

impl Seen {
    pub fn to_json(&self) -> Value {
        json!({"tag": self.tag, "template": self.template, "divisions": self.divisions,
            "first_battle": self.first_battle, "last_battle": self.last_battle,
            "first_seen": self.first_seen, "last_seen": self.last_seen,
            "terrain": self.terrain, "battles": self.battles})
    }

    fn from_json(v: &Value) -> Option<Seen> {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Some(Seen {
            tag: v["tag"].as_str()?.to_string(),
            template: v["template"].as_str()?.to_string(),
            divisions: v["divisions"].as_u64().unwrap_or(0),
            first_battle: v["first_battle"].as_i64().unwrap_or(0),
            last_battle: v["last_battle"].as_i64().unwrap_or(0),
            first_seen: s("first_seen"),
            last_seen: s("last_seen"),
            terrain: s("terrain"),
            battles: v["battles"].as_u64().unwrap_or(0),
        })
    }
}

/// (tag, template) -> entry.
pub type Store = BTreeMap<(String, String), Seen>;

fn date_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        // hoi4_battles: {"raw", "iso"}
        Value::Object(o) => o
            .get("iso")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    }
}

/// The opposing divisions of every battle of a `hoi4_battles` read in which our side is named
/// (`our_side`); pure. A battle without our side (an `all` read) adds nothing.
pub fn observe(store: &mut Store, read: &Value) -> usize {
    let date = date_text(&read["date"]);
    let mut added = 0;
    for b in read["list"].as_array().into_iter().flatten() {
        let theirs = match b["our_side"].as_str() {
            Some("attacker") => &b["defender"],
            Some("defender") => &b["attacker"],
            _ => continue,
        };
        let id = b["id"].as_i64().unwrap_or(0);
        let terrain = b["terrain"].as_str().unwrap_or("").to_string();
        let mut here: BTreeMap<(String, String), u64> = BTreeMap::new();
        for d in theirs["engaged_divisions"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(theirs["reserve_divisions"].as_array().into_iter().flatten())
        {
            let (Some(tag), Some(t)) = (d["tag"].as_str(), d["template"].as_str()) else {
                continue;
            };
            if tag.is_empty() || t.is_empty() {
                continue;
            }
            *here.entry((tag.to_string(), t.to_string())).or_default() += 1;
        }
        for (k, n) in here {
            let e = store.entry(k.clone()).or_insert_with(|| {
                added += 1;
                Seen {
                    tag: k.0.clone(),
                    template: k.1.clone(),
                    first_battle: id,
                    first_seen: date.clone(),
                    ..Default::default()
                }
            });
            if e.last_battle != id {
                e.battles += 1;
            }
            e.last_battle = id;
            e.last_seen = date.clone();
            e.terrain = terrain.clone();
            e.divisions = e.divisions.max(n);
        }
    }
    added
}

pub fn path(run: &Path) -> std::path::PathBuf {
    run.join("sim").join("seen.json")
}

pub fn load(run: &Path) -> Store {
    let mut out = Store::new();
    let Ok(t) = std::fs::read_to_string(path(run)) else {
        return out;
    };
    let Ok(v) = serde_json::from_str::<Value>(&t) else {
        return out;
    };
    for s in v["seen"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Seen::from_json)
    {
        out.insert((s.tag.clone(), s.template.clone()), s);
    }
    out
}

pub fn save(run: &Path, store: &Store) {
    let p = path(run);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let v = json!({"source": "hoi4_battles of the player's own battles (FAIR: what the battle screen shows)",
        "seen": store.values().map(Seen::to_json).collect::<Vec<_>>()});
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}
