//! Legibility for recorded play: what each template, army and army group on screen IS, so a
//! viewer can tell them apart (`hoi4_legibility`).
//!
//! Division counters. The game draws a division's counter from its template: the sprite of the
//! highest-`priority` battalion (`common/units`, `sprite` / `priority`), so two infantry templates
//! always show the same infantry counter. On top the designer offers a template SYMBOL: "Default
//! symbol" (the type counter) or one of the pictures `GFX_div_templ_<n>_large` / `_small`
//! (`interface/*.gfx`, vanilla 1.20: 101 pictures `custom_template_000..121.dds`). The pictures
//! carry no category in the files, so their meaning comes from a catalogue described by eye
//! (`legibility_icons.json`, keyed by texture file name); a picture nobody described (a mod's) is
//! listed for the agent to look at and is never chosen by the rule.
//!
//! The rule (`choose`): meaning first, never random. A symbol is chosen only when its catalogue
//! meaning names the template's own type (armour, infantry, marine, ...), or an any-type style the
//! plan or user names for that template (elite, shock, guards, special). Within one counter type
//! the largest template keeps the game's default symbol (its type counter already says what it
//! is); the others take the type's other pictures in catalogue order; when the type has no more,
//! the template keeps the default and its NAME tells it apart. A picture of another type is never
//! taken to make a template distinct. A symbol a human set is kept.
//!
//! Every function here is pure; the tool reads memory and files and hands the rows in.

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The vanilla symbol pictures described by eye (HOI4 1.20.1.0).
const VANILLA: &str = include_str!("legibility_icons.json");

/// Styles that fit a template of any type (the plan or a user names them).
pub const ANY_TYPE: &[&str] = &["elite", "shock", "guards", "special"];

/// One symbol picture the game offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Icon {
    /// the number in `GFX_div_templ_<n>_large`: the symbol's id
    pub index: u32,
    pub sprite: String,
    /// texture path as the sprite names it (relative to the game or mod folder)
    pub texture: String,
    /// what the picture shows, None when nobody described it yet
    pub shows: Option<String>,
    /// unit-type and style meanings (empty = none known: never chosen by the rule)
    pub meaning: Vec<String>,
}

impl Icon {
    pub fn to_json(&self) -> Value {
        json!({"id": self.index, "sprite": self.sprite, "texture": self.texture,
            "shows": self.shows, "meaning": self.meaning, "described": self.shows.is_some()})
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// `GFX_div_templ_<n>_large` sprites of a `.gfx` text, in file order: (n, sprite, texture).
pub fn parse_template_icons(gfx: &str) -> Vec<(u32, String, String)> {
    let mut out = Vec::new();
    for line in gfx.lines() {
        let line = line.split('#').next().unwrap_or("");
        let Some(at) = line.find("GFX_div_templ_") else {
            continue;
        };
        let name: String = line[at..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        let Some(index) = name
            .strip_prefix("GFX_div_templ_")
            .and_then(|r| r.strip_suffix("_large"))
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let lower = line.to_ascii_lowercase();
        let Some(t) = lower.find("texturefile") else {
            continue;
        };
        let rest = &line[t..];
        let texture = rest.split('"').nth(1).unwrap_or("").replace("//", "/");
        out.push((index, name, texture));
    }
    out
}

/// The catalogue: every template symbol the given `.gfx` texts define (later texts, a mod's,
/// replace earlier ones of the same sprite), described from the vanilla catalogue by texture file.
pub fn catalogue(gfx_texts: &[&str]) -> Vec<Icon> {
    let vanilla: Value = serde_json::from_str(VANILLA).unwrap_or(Value::Null);
    let described: HashMap<String, (String, Vec<String>)> = vanilla["icons"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            let meaning = r["meaning"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect();
            (
                r["file"].as_str().unwrap_or("").to_ascii_lowercase(),
                (r["shows"].as_str().unwrap_or("").to_string(), meaning),
            )
        })
        .collect();
    let mut by_index: BTreeMap<u32, Icon> = BTreeMap::new();
    for text in gfx_texts {
        for (index, sprite, texture) in parse_template_icons(text) {
            let known = described.get(&file_name(&texture).to_ascii_lowercase());
            by_index.insert(
                index,
                Icon {
                    index,
                    sprite,
                    shows: known.map(|k| k.0.clone()),
                    meaning: known.map(|k| k.1.clone()).unwrap_or_default(),
                    texture,
                },
            );
        }
    }
    by_index.into_values().collect()
}

/// What the meanings mean, for the tool's answer.
pub fn meanings() -> Value {
    let vanilla: Value = serde_json::from_str(VANILLA).unwrap_or(Value::Null);
    vanilla["meanings"].clone()
}

/// A battalion definition from `common/units`: what its counter shows and how it ranks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UnitDef {
    pub sprite: String,
    pub priority: i64,
    pub categories: Vec<String>,
    pub group: String,
}

/// `sub_units = { key = { sprite = .. priority = .. group = .. categories = { .. } } }` blocks.
pub fn parse_units(text: &str) -> HashMap<String, UnitDef> {
    let mut tokens: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        let spaced = line
            .replace('{', " { ")
            .replace('}', " } ")
            .replace('=', " = ");
        tokens.extend(
            spaced
                .split_whitespace()
                .map(|t| t.trim_matches('"').to_string()),
        );
    }
    let mut out = HashMap::new();
    let mut i = 0;
    let mut depth = 0usize;
    let mut in_sub_units = false;
    while i < tokens.len() {
        let t = tokens[i].as_str();
        if t == "{" {
            depth += 1;
        } else if t == "}" {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                in_sub_units = false;
            }
        } else if depth == 0 && t == "sub_units" {
            in_sub_units = true;
        } else if in_sub_units
            && depth == 1
            && tokens.get(i + 1).map(String::as_str) == Some("=")
            && tokens.get(i + 2).map(String::as_str) == Some("{")
        {
            let key = t.to_string();
            let mut def = UnitDef::default();
            let mut j = i + 3;
            let mut d = 1usize;
            while j < tokens.len() && d > 0 {
                let u = tokens[j].as_str();
                match u {
                    "{" => d += 1,
                    "}" => d -= 1,
                    _ if d == 1 && tokens.get(j + 1).map(String::as_str) == Some("=") => {
                        let v = tokens.get(j + 2).cloned().unwrap_or_default();
                        match u {
                            "sprite" => def.sprite = v,
                            "priority" => def.priority = v.parse().unwrap_or(0),
                            "group" => def.group = v,
                            "categories" if v == "{" => {
                                let mut k = j + 3;
                                while k < tokens.len() && tokens[k] != "}" {
                                    def.categories.push(tokens[k].clone());
                                    k += 1;
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            out.insert(key, def);
            i = j;
            continue;
        }
        i += 1;
    }
    out
}

/// The unit type a battalion's counter shows, from its key, sprite and categories (the game's own
/// naming of its unit types; a mod's battalion reads the same way when it follows the naming).
pub fn type_of(key: &str, def: Option<&UnitDef>) -> &'static str {
    let mut words = key.to_ascii_lowercase();
    if let Some(d) = def {
        words.push(' ');
        words.push_str(&d.sprite.to_ascii_lowercase());
        for c in &d.categories {
            words.push(' ');
            words.push_str(&c.to_ascii_lowercase());
        }
    }
    let has = |w: &[&str]| w.iter().any(|x| words.contains(x));
    if has(&["paratrooper", "airborne"]) {
        "airborne"
    } else if has(&["marine"]) {
        "marine"
    } else if has(&["mountain"]) {
        "mountain"
    } else if has(&["armor", "armour", "tank"]) {
        "armor"
    } else if has(&["motorized", "mechanized", "motorised", "mechanised"]) {
        "mobile"
    } else if has(&["cavalry", "camel"]) {
        "cavalry"
    } else if has(&["militia", "police", "garrison", "security"]) {
        "garrison"
    } else if has(&["artillery", "rocket"]) {
        "artillery"
    } else if has(&["infantry", "irregular", "bicycle"]) {
        "infantry"
    } else {
        "other"
    }
}

/// A template as the rule sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TemplateIn {
    pub name: String,
    /// combat battalions (columns), keys from `common/units`
    pub battalions: Vec<String>,
    pub divisions: usize,
    /// a style the plan or a user names for it (a meaning, e.g. "elite"), else empty
    pub style: Vec<String>,
    /// the symbol it carries now: None = the default or unknown; Some(n) set by a human unless
    /// `ours` says the rule set it
    pub current: Option<u32>,
    pub ours: bool,
}

/// The rule's answer for one template.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub template: String,
    /// the counter the game draws (the highest-priority battalion's sprite)
    pub counter: String,
    pub unit_type: String,
    /// None = the game's default symbol (its type counter)
    pub symbol: Option<u32>,
    /// default | variant | style | by_name | human
    pub how: &'static str,
}

impl Choice {
    pub fn to_json(&self, icons: &[Icon]) -> Value {
        let shows = self
            .symbol
            .and_then(|n| icons.iter().find(|i| i.index == n))
            .and_then(|i| i.shows.clone());
        json!({"template": self.template, "counter": self.counter, "unit_type": self.unit_type,
            "symbol": self.symbol, "symbol_shows": shows.unwrap_or_else(|| "the default type counter".into()),
            "how": self.how})
    }
}

/// The battalion whose sprite the counter shows: the highest priority, the first on a tie.
pub fn counter_unit<'a>(t: &'a TemplateIn, units: &HashMap<String, UnitDef>) -> Option<&'a str> {
    let mut best: Option<(&str, i64)> = None;
    for b in &t.battalions {
        let p = units.get(b).map_or(0, |d| d.priority);
        if best.is_none_or(|(_, q)| p > q) {
            best = Some((b.as_str(), p));
        }
    }
    best.map(|(b, _)| b)
}

fn fits(icon: &Icon, unit_type: &str, style: &[String]) -> bool {
    if style.is_empty() {
        return icon.meaning.iter().any(|m| m == unit_type);
    }
    // a named style: the picture means that style, and it is an any-type style or the type itself
    style.iter().any(|s| {
        icon.meaning.iter().any(|m| m == s) && (ANY_TYPE.contains(&s.as_str()) || s == unit_type)
    })
}

/// The symbol of every template, by meaning (see the module comment). Deterministic: the same
/// rows give the same answer on every tick, so nothing churns.
pub fn choose(
    templates: &[TemplateIn],
    units: &HashMap<String, UnitDef>,
    icons: &[Icon],
) -> Vec<Choice> {
    let mut order: Vec<&TemplateIn> = templates.iter().collect();
    order.sort_by(|a, b| b.divisions.cmp(&a.divisions).then(a.name.cmp(&b.name)));
    let mut used: HashSet<u32> = templates
        .iter()
        .filter(|t| !t.ours)
        .filter_map(|t| t.current)
        .collect();
    let mut default_taken: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for t in order {
        let unit = counter_unit(t, units).unwrap_or("").to_string();
        let def = units.get(&unit);
        let counter = def
            .map(|d| d.sprite.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| unit.clone());
        let unit_type = type_of(&unit, def).to_string();
        let mut choice = Choice {
            template: t.name.clone(),
            counter: counter.clone(),
            unit_type: unit_type.clone(),
            symbol: None,
            how: "default",
        };
        if let (Some(n), false) = (t.current, t.ours) {
            choice.symbol = Some(n);
            choice.how = "human";
            out.push(choice);
            continue;
        }
        let pick = |used: &HashSet<u32>| {
            icons
                .iter()
                .filter(|i| !used.contains(&i.index))
                .find(|i| fits(i, &unit_type, &t.style))
                .map(|i| i.index)
        };
        if !t.style.is_empty() {
            if let Some(n) = pick(&used) {
                used.insert(n);
                choice.symbol = Some(n);
                choice.how = "style";
                out.push(choice);
                continue;
            }
        }
        if default_taken.insert(counter.clone()) {
            out.push(choice);
            continue;
        }
        // a second template of the same counter: the type's next picture, else its name
        let next = icons
            .iter()
            .filter(|i| !used.contains(&i.index))
            .find(|i| fits(i, &unit_type, &[]))
            .map(|i| i.index);
        match next {
            Some(n) => {
                used.insert(n);
                choice.symbol = Some(n);
                choice.how = "variant";
            }
            None => choice.how = "by_name",
        }
        out.push(choice);
    }
    out
}

/// A user's or agent's request by description ("the skull", "palm beach", "crossed swords",
/// "31"): `resolved` when one picture matches best, else the equally good candidates; with no
/// word in common the nearest by shared letters.
pub fn find(query: &str, icons: &[Icon]) -> Value {
    let q = query.trim().to_ascii_lowercase();
    if let Ok(n) = q.trim_start_matches('#').parse::<u32>() {
        return match icons.iter().find(|i| i.index == n) {
            Some(i) => json!({"resolved": i.to_json(), "candidates": []}),
            None => json!({"resolved": null, "candidates": [], "why": "no symbol with that id"}),
        };
    }
    let stop = [
        "the", "a", "an", "of", "and", "with", "icon", "symbol", "on", "in", "one",
    ];
    let words: Vec<String> = q
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() > 1 && !stop.contains(w))
        .map(|w| w.trim_end_matches('s').to_string())
        .collect();
    let score = |i: &Icon| -> usize {
        let text = format!(
            "{} {}",
            i.shows.clone().unwrap_or_default(),
            i.meaning.join(" ")
        )
        .to_ascii_lowercase();
        let have: Vec<String> = text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .map(|w| w.trim_end_matches('s').to_string())
            .collect();
        words.iter().filter(|w| have.contains(w)).count()
    };
    let best = icons.iter().map(score).max().unwrap_or(0);
    if best == 0 {
        // nearest: the pictures sharing the most letter pairs with the request
        let pairs = |s: &str| -> HashSet<String> {
            let c: Vec<char> = s.chars().collect();
            c.windows(2).map(|w| w.iter().collect()).collect()
        };
        let qp = pairs(&q);
        let mut near: Vec<(usize, &Icon)> = icons
            .iter()
            .filter(|i| i.shows.is_some())
            .map(|i| {
                (
                    pairs(i.shows.as_deref().unwrap_or(""))
                        .intersection(&qp)
                        .count(),
                    i,
                )
            })
            .collect();
        near.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.index.cmp(&b.1.index)));
        return json!({"resolved": null, "why": "no picture matches; the nearest",
            "candidates": near.iter().take(5).map(|(_, i)| i.to_json()).collect::<Vec<_>>()});
    }
    let top: Vec<&Icon> = icons.iter().filter(|i| score(i) == best).collect();
    if top.len() == 1 {
        json!({"resolved": top[0].to_json(), "candidates": []})
    } else {
        json!({"resolved": null, "why": "several pictures match equally: pick one by id",
            "candidates": top.iter().map(|i| i.to_json()).collect::<Vec<_>>()})
    }
}

/// Whether an explicit picture fits a template's type (an explicit user request is honoured but
/// a picture of another unit type comes back with a warning).
pub fn request_fits(icon: &Icon, unit_type: &str) -> bool {
    icon.meaning
        .iter()
        .any(|m| m == unit_type || ANY_TYPE.contains(&m.as_str()))
}

/// Army names a viewer cannot read: the game's numbered defaults ("Army 3", "3. Armee"): a name
/// whose words without its digits are shared by another numbered army.
pub fn generic_army_names(names: &[String]) -> Vec<String> {
    let stem = |n: &str| -> Option<String> {
        if !n.chars().any(|c| c.is_ascii_digit()) {
            return None;
        }
        Some(
            n.chars()
                .filter(|c| !c.is_ascii_digit() && *c != '.')
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        )
    };
    let mut count: HashMap<String, usize> = HashMap::new();
    for n in names {
        if let Some(s) = stem(n) {
            *count.entry(s).or_default() += 1;
        }
    }
    names
        .iter()
        .filter(|n| stem(n).is_some_and(|s| count.get(&s).copied().unwrap_or(0) > 1))
        .cloned()
        .collect()
}

/// An uncompressed 32-bit DDS picture (the symbol textures) as RGBA rows.
pub fn decode_dds(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let u32_at = |o: usize| -> Option<u32> {
        bytes
            .get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    if bytes.get(0..4) != Some(b"DDS ") {
        return None;
    }
    let height = u32_at(12)? as usize;
    let width = u32_at(16)? as usize;
    let flags = u32_at(80)?;
    let bits = u32_at(88)?;
    if flags & 0x40 == 0 || bits != 32 || width == 0 || height == 0 || width > 4096 {
        return None;
    }
    let masks = [u32_at(92)?, u32_at(96)?, u32_at(100)?, u32_at(104)?];
    let data = bytes.get(128..128 + width * height * 4)?;
    let channel = |px: u32, mask: u32| -> u8 {
        if mask == 0 {
            return 255;
        }
        ((px & mask) >> mask.trailing_zeros()) as u8
    };
    let mut out = Vec::with_capacity(width * height * 4);
    for p in data.chunks_exact(4) {
        let px = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
        out.extend(masks.iter().map(|m| channel(px, *m)));
    }
    Some((width, height, out))
}

/// A contact sheet: the pictures in rows of `per_row` on a grey ground, left to right, top to
/// bottom, in the order given (RGB, for `screenshot::png`). Each cell is `cell` wide and high.
pub fn sheet(
    pictures: &[(usize, usize, Vec<u8>)],
    per_row: usize,
    cell: (usize, usize),
) -> (usize, usize, Vec<u8>) {
    let per_row = per_row.max(1);
    let rows = pictures.len().div_ceil(per_row).max(1);
    let (w, h) = (per_row * cell.0, rows * cell.1);
    let mut rgb = vec![70u8; w * h * 3];
    for (n, (pw, ph, px)) in pictures.iter().enumerate() {
        let (x0, y0) = ((n % per_row) * cell.0, (n / per_row) * cell.1);
        for y in 0..(*ph).min(cell.1) {
            for x in 0..(*pw).min(cell.0) {
                let s = (y * pw + x) * 4;
                let a = px[s + 3] as u32;
                let d = ((y0 + y) * w + x0 + x) * 3;
                for c in 0..3 {
                    let bg = rgb[d + c] as u32;
                    rgb[d + c] = ((px[s + c] as u32 * a + bg * (255 - a)) / 255) as u8;
                }
            }
        }
    }
    (w, h, rgb)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GFX: &str = r#"
	spriteType = { name = "GFX_div_templ_1_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_001.dds" }
	spriteType = { name = "GFX_div_templ_3_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_003.dds" }
	spriteType = { name = "GFX_div_templ_7_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_007.dds" }
	spriteType = { name = "GFX_div_templ_31_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_031.dds" }
	spriteType = { name = "GFX_div_templ_32_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_032.dds" }
	spriteType = { name = "GFX_div_templ_34_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_034.dds" }
	spriteType = { name = "GFX_div_templ_38_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_038.dds" }
	spriteType = { name = "GFX_div_templ_40_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_040.dds" }
	spriteType = { name = "GFX_div_templ_84_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_084.dds" }
	spriteType = { name = "GFX_div_templ_98_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_098.dds" }
	spriteType = { name = "GFX_div_templ_99_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_099.dds" }
	spriteType = { name = "GFX_div_templ_119_large"	textureFile = "gfx/interface/counters/division_templates_large/custom_template_119.dds" }
	spriteType = { name = "GFX_div_templ_3_small"	textureFile = "gfx/interface/counters/division_templates_small/custom_template_003.dds" }
"#;

    const UNITS: &str = r#"
sub_units = {
	infantry = { sprite = infantry priority = 600 group = infantry categories = { category_front_line category_light_infantry } }
	artillery_brigade = { sprite = artillery priority = 300 group = combat_support categories = { category_artillery } }
	medium_armor = { sprite = medium_armor priority = 2502 group = armor categories = { category_tanks } }
	motorized = { sprite = motorized priority = 1200 group = mobile }
	mountaineers = { sprite = mountaineers priority = 800 group = infantry }
	marine = { sprite = marine priority = 800 group = infantry }
	cavalry = { sprite = cavalry priority = 610 group = mobile categories = { category_cavalry } }
}
"#;

    fn units() -> HashMap<String, UnitDef> {
        parse_units(UNITS)
    }

    fn t(name: &str, bats: &[&str], divisions: usize) -> TemplateIn {
        TemplateIn {
            name: name.into(),
            battalions: bats.iter().map(|b| b.to_string()).collect(),
            divisions,
            ..TemplateIn::default()
        }
    }

    fn icon(icons: &[Icon], n: u32) -> &Icon {
        icons.iter().find(|i| i.index == n).unwrap()
    }

    #[test]
    fn the_catalogue_reads_large_sprites_and_describes_them_by_file() {
        let icons = catalogue(&[GFX]);
        assert_eq!(
            icons.len(),
            12,
            "the _small sprite is not a separate symbol"
        );
        assert_eq!(icon(&icons, 1).shows.as_deref(), Some("a skull"));
        assert!(icon(&icons, 40).shows.as_deref().unwrap().contains("palm"));
        assert!(icon(&icons, 31).meaning.contains(&"armor".to_string()));
        // a mod's own picture is listed but undescribed and has no meaning
        let modded = r#"spriteType = { name = "GFX_div_templ_500_large" textureFile = "gfx/mod/my_icon.dds" }"#;
        let icons = catalogue(&[GFX, modded]);
        let m = icon(&icons, 500);
        assert!(m.shows.is_none() && m.meaning.is_empty());
    }

    #[test]
    fn the_vanilla_catalogue_describes_every_vanilla_picture() {
        let v: Value = serde_json::from_str(VANILLA).unwrap();
        let rows = v["icons"].as_array().unwrap();
        assert_eq!(rows.len(), 101);
        let known: HashSet<&str> = v["meanings"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        for r in rows {
            assert!(!r["shows"].as_str().unwrap().is_empty());
            for m in r["meaning"].as_array().unwrap() {
                assert!(known.contains(m.as_str().unwrap()), "{r}");
            }
        }
    }

    /// On a game folder (`HOI4_GAME_DIR`, skipped without it): every vanilla picture is found
    /// and described, and the vanilla battalions read with their counters.
    #[test]
    fn the_catalogue_builds_from_a_game_folder() {
        let Ok(dir) = std::env::var("HOI4_GAME_DIR") else {
            return;
        };
        let dir = std::path::Path::new(&dir);
        let read = |sub: &str, ext: &str| -> Vec<String> {
            let mut files: Vec<_> = std::fs::read_dir(dir.join(sub))
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == ext))
                .collect();
            files.sort();
            files
                .iter()
                .map(|p| String::from_utf8_lossy(&std::fs::read(p).unwrap()).into_owned())
                .collect()
        };
        let gfx = read("interface", "gfx");
        let icons = catalogue(&gfx.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(icons.len(), 101);
        assert!(icons.iter().all(|i| i.shows.is_some()));
        let mut units = HashMap::new();
        for t in read("common/units", "txt") {
            units.extend(parse_units(&t));
        }
        assert_eq!(type_of("medium_armor", units.get("medium_armor")), "armor");
        assert_eq!(type_of("infantry", units.get("infantry")), "infantry");
        assert_eq!(type_of("paratrooper", units.get("paratrooper")), "airborne");
        assert!(units["medium_armor"].priority > units["infantry"].priority);
        let pic = std::fs::read(dir.join(&icons[0].texture)).unwrap();
        assert!(decode_dds(&pic).is_some());
    }

    #[test]
    fn units_parse_sprite_priority_and_categories() {
        let u = units();
        assert_eq!(u["medium_armor"].priority, 2502);
        assert_eq!(u["infantry"].sprite, "infantry");
        assert!(u["cavalry"]
            .categories
            .contains(&"category_cavalry".to_string()));
        assert_eq!(type_of("medium_armor", u.get("medium_armor")), "armor");
        assert_eq!(type_of("mountaineers", u.get("mountaineers")), "mountain");
        assert_eq!(type_of("cavalry", u.get("cavalry")), "cavalry");
    }

    #[test]
    fn the_counter_is_the_highest_priority_battalion() {
        let u = units();
        let pz = t("Panzer", &["medium_armor", "motorized", "motorized"], 3);
        assert_eq!(counter_unit(&pz, &u), Some("medium_armor"));
        let inf = t("Inf", &["infantry", "artillery_brigade"], 1);
        assert_eq!(counter_unit(&inf, &u), Some("infantry"));
    }

    #[test]
    fn one_template_per_type_keeps_the_default_type_counter() {
        let icons = catalogue(&[GFX]);
        let c = choose(
            &[t("Inf", &["infantry"], 40), t("Pz", &["medium_armor"], 5)],
            &units(),
            &icons,
        );
        assert!(c.iter().all(|c| c.symbol.is_none() && c.how == "default"));
    }

    #[test]
    fn same_type_templates_get_their_type_pictures_and_never_another_types() {
        let icons = catalogue(&[GFX]);
        let rows = [
            t("Infanterie-Division", &["infantry"], 60),
            t("Infanterie Division", &["infantry"], 20),
            t("Reserve", &["infantry"], 10),
            t("Panzer-Division", &["medium_armor"], 6),
            t("Panzer-Division (M)", &["medium_armor"], 2),
            t("Leichte", &["medium_armor"], 1),
            t("Leichte 2", &["medium_armor"], 1),
        ];
        let c = choose(&rows, &units(), &icons);
        let by = |n: &str| c.iter().find(|c| c.template == n).unwrap();
        assert_eq!(
            by("Infanterie-Division").symbol,
            None,
            "the largest keeps the default"
        );
        for ch in &c {
            if let Some(n) = ch.symbol {
                assert!(
                    icon(&icons, n).meaning.contains(&ch.unit_type),
                    "{} got {} which is not a {} picture",
                    ch.template,
                    n,
                    ch.unit_type
                );
            }
        }
        // armour has two tank pictures in this catalogue: the third and fourth tank templates
        // keep the default and are told apart by name, never by an infantry or marine picture
        let tanks: Vec<&Choice> = c.iter().filter(|c| c.unit_type == "armor").collect();
        assert_eq!(tanks.iter().filter(|c| c.how == "by_name").count(), 1);
        assert_eq!(tanks.iter().filter(|c| c.how == "variant").count(), 2);
        let mut seen = HashSet::new();
        assert!(
            c.iter().filter_map(|c| c.symbol).all(|n| seen.insert(n)),
            "no picture twice"
        );
    }

    #[test]
    fn a_type_without_pictures_is_told_apart_by_name() {
        let icons = catalogue(&[GFX]);
        let rows = [
            t("Gebirgs A", &["mountaineers"], 3),
            t("Gebirgs B", &["mountaineers"], 2),
        ];
        let c = choose(&rows, &units(), &icons);
        assert_eq!(c[0].how, "default");
        assert_eq!(c[1].how, "by_name");
        assert_eq!(c[1].symbol, None);
    }

    #[test]
    fn a_named_style_takes_a_designed_picture_that_fits() {
        let icons = catalogue(&[GFX]);
        let mut shock = t("Sturm", &["infantry"], 4);
        shock.style = vec!["elite".into()];
        let mut sea = t("Marines", &["marine"], 2);
        sea.style = vec!["marine".into()];
        let c = choose(&[shock, sea], &units(), &icons);
        let s = c.iter().find(|c| c.template == "Sturm").unwrap();
        assert_eq!(s.how, "style");
        assert!(icon(&icons, s.symbol.unwrap())
            .meaning
            .contains(&"elite".to_string()));
        let m = c.iter().find(|c| c.template == "Marines").unwrap();
        assert!(icon(&icons, m.symbol.unwrap())
            .meaning
            .contains(&"marine".to_string()));
        // a type style of ANOTHER type is not honoured: an infantry template asking for "marine"
        let mut wrong = t("Inf", &["infantry"], 1);
        wrong.style = vec!["marine".into()];
        let c = choose(&[wrong], &units(), &icons);
        assert_ne!(c[0].how, "style");
    }

    #[test]
    fn generic_pictures_are_never_chosen_and_nothing_is_random() {
        let icons = catalogue(&[GFX]);
        let rows: Vec<TemplateIn> = (0..8)
            .map(|n| t(&format!("Inf {n}"), &["infantry"], 10 - n))
            .collect();
        let a = choose(&rows, &units(), &icons);
        let b = choose(&rows, &units(), &icons);
        assert_eq!(a, b, "the same rows give the same answer");
        for ch in &a {
            if let Some(n) = ch.symbol {
                assert!(!icon(&icons, n).meaning.contains(&"generic".to_string()));
                assert!(icon(&icons, n).meaning.contains(&"infantry".to_string()));
            }
        }
        // the skull (elite only) never goes to an infantry template without that style
        assert!(a.iter().all(|c| c.symbol != Some(1)));
    }

    #[test]
    fn a_humans_symbol_is_kept_and_ours_is_stable() {
        let icons = catalogue(&[GFX]);
        let mut h = t("Inf B", &["infantry"], 5);
        h.current = Some(40);
        let rows = [t("Inf A", &["infantry"], 9), h];
        let c = choose(&rows, &units(), &icons);
        assert_eq!(c[1].how, "human");
        assert_eq!(c[1].symbol, Some(40));
        // the rule's own earlier symbol does not block it from choosing the same again
        let first = choose(
            &[t("A", &["infantry"], 9), t("B", &["infantry"], 5)],
            &units(),
            &icons,
        );
        let mut again_b = t("B", &["infantry"], 5);
        again_b.current = first[1].symbol;
        again_b.ours = true;
        let second = choose(&[t("A", &["infantry"], 9), again_b], &units(), &icons);
        assert_eq!(first, second);
    }

    #[test]
    fn requests_by_description_resolve_to_a_picture() {
        let icons = catalogue(&[GFX]);
        let skull = find("apply the skull icon", &icons);
        assert!(
            skull["resolved"].is_null(),
            "skull alone matches the skull and the skull tank"
        );
        assert_eq!(skull["candidates"].as_array().unwrap().len(), 2);
        let beach = find("palm beach", &icons);
        assert_eq!(beach["resolved"]["id"], 40);
        let swords = find("crossed swords", &icons);
        assert_eq!(swords["resolved"]["id"], 38);
        let by_id = find("31", &icons);
        assert_eq!(by_id["resolved"]["id"], 31);
        let none = find("zzz", &icons);
        assert!(none["resolved"].is_null() && !none["candidates"].as_array().unwrap().is_empty());
        assert!(!request_fits(icon(&icons, 40), "armor"));
        assert!(request_fits(icon(&icons, 38), "armor"));
    }

    #[test]
    fn numbered_default_army_names_are_found() {
        let names: Vec<String> = [
            "Army 1",
            "Army 7",
            "Armee Pommern",
            "North_strike",
            "Army Group 1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(generic_army_names(&names), vec!["Army 1", "Army 7"]);
    }

    #[test]
    fn uncompressed_dds_decodes_and_sheets_compose() {
        let mut b = vec![0u8; 128 + 2 * 4];
        b[0..4].copy_from_slice(b"DDS ");
        b[12..16].copy_from_slice(&1u32.to_le_bytes());
        b[16..20].copy_from_slice(&2u32.to_le_bytes());
        b[80..84].copy_from_slice(&0x41u32.to_le_bytes());
        b[88..92].copy_from_slice(&32u32.to_le_bytes());
        for (o, m) in [
            (92, 0xff0000u32),
            (96, 0xff00),
            (100, 0xff),
            (104, 0xff000000),
        ] {
            b[o..o + 4].copy_from_slice(&m.to_le_bytes());
        }
        b[128..132].copy_from_slice(&0xff_10_20_30u32.to_le_bytes());
        let (w, h, px) = decode_dds(&b).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(&px[0..4], &[0x10, 0x20, 0x30, 0xff]);
        let (sw, sh, rgb) = sheet(&[(w, h, px)], 4, (3, 2));
        assert_eq!((sw, sh, rgb.len()), (12, 2, 12 * 2 * 3));
        assert_eq!(&rgb[0..3], &[0x10, 0x20, 0x30]);
    }
}
