//! `hoi4_legibility`: what each template, army and army group on screen is, for a viewer (see
//! `crate::legibility` for the rule). Ops: `icons` (the symbol catalogue of the loaded game and
//! mods, with a contact sheet image), `find` (a picture by description: "the skull", "palm
//! beach", "crossed swords", or an id), `map` (template -> counter, unit type, chosen symbol and
//! why; armies and army groups -> generic or named), `apply` (what would be set and the honest
//! state of the command), `show` (the map plus a screenshot, built in `macos.rs`).
//!
//! Pure reads: no lease, no input. The symbol and insignia commands of the game
//! (CSetDivisionTemplateSymbolCommand, CSetOrderGroupIconAndColorCommand) are not mapped in the
//! in-process module yet, so `apply` answers `symbol_command_not_mapped` with the choice; names go
//! through hoi4_template_rename / hoi4_army_rename as before.

use super::{armies, mapdata, template_get};
use crate::error::{Error, Result};
use crate::legibility::{self, Icon, TemplateIn, UnitDef};
use crate::platform::Process;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub(super) const TOOL: &str = "hoi4_legibility";

pub(super) fn tool() -> Value {
    json!({"name": TOOL, "description": "Legibility of the units on screen for viewers (pure read, no lease, no input). op=icons: every division-template SYMBOL the game and loaded mods offer (GFX_div_templ_<id>), each with what it shows and its unit-type meaning (described by eye for vanilla; a mod's undescribed pictures come back with described:false and appear in the image for you to describe) plus a contact sheet image (10 per row, in the order listed). op=find {query}: a picture by description or id (\"skull\", \"palm beach\", \"crossed swords\", \"31\"): resolved, or the equal candidates, or the nearest, with their image. op=map {styles?: {template: style}}: per own template the counter the game draws (its highest-priority battalion), its unit type, the symbol the rule gives it (meaning first, never random: the largest template of a type keeps the default type counter, others of the same type take that type's own pictures, else the name tells them apart; a picture of another type is never used; a style such as elite/shock/guards/special or the type itself may be named per template) and the armies and army groups still carrying the game's numbered default names. op=apply {template, symbol?}: the symbol for one template (by the rule, or an explicit id; a picture of another unit type is refused as symbol_wrong_type): answers symbol_command_not_mapped until the game's symbol command is mapped (names: hoi4_template_rename, hoi4_army_rename). op=show {region?}: the map plus a screenshot of the game window so you can see the result.", "inputSchema": {"type": "object", "properties": {"op": {"type": "string", "enum": ["icons", "find", "map", "apply", "show"]}, "query": {"type": "string", "maxLength": 120}, "template": {"type": "string", "maxLength": 128}, "symbol": {"type": "integer", "minimum": 0, "maximum": 100000}, "styles": {"type": "object", "additionalProperties": {"type": "string", "maxLength": 32}}, "region": {"type": "array", "items": {"type": "integer"}, "minItems": 4, "maxItems": 4}}, "required": ["op"], "additionalProperties": false}, "annotations": {"readOnlyHint": true}})
}

fn dirs(process: &dyn Process) -> Result<(PathBuf, PathBuf)> {
    let exe = process
        .identity()
        .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
        .exe
        .clone();
    Ok((mapdata::game_dir(&exe)?, mapdata::install_dir(&exe)?))
}

fn read_folder(dir: &Path, ext: &str) -> Vec<String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == ext))
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|p| std::fs::read(p).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .collect()
}

fn icons(content: &Path) -> Vec<Icon> {
    let texts = read_folder(&content.join("interface"), "gfx");
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    legibility::catalogue(&refs)
}

fn units(content: &Path) -> HashMap<String, UnitDef> {
    let mut out = HashMap::new();
    for text in read_folder(&content.join("common").join("units"), "txt") {
        out.extend(legibility::parse_units(&text));
    }
    out
}

/// A contact sheet of these pictures (10 per row) as an image item, None when none decodes.
fn sheet(content: &Path, install: &Path, icons: &[&Icon]) -> Option<Value> {
    let pictures: Vec<(usize, usize, Vec<u8>)> = icons
        .iter()
        .map(|i| {
            [content, install]
                .iter()
                .find_map(|d| std::fs::read(d.join(&i.texture)).ok())
                .and_then(|b| legibility::decode_dds(&b))
                .unwrap_or_else(|| (1, 1, vec![0, 0, 0, 0]))
        })
        .collect();
    if pictures.iter().all(|p| p.0 == 1) {
        return None;
    }
    let cell = pictures
        .iter()
        .fold((1, 1), |c, p| (c.0.max(p.0 + 6), c.1.max(p.1 + 6)));
    let (w, h, rgb) = legibility::sheet(&pictures, 10, cell);
    let png = crate::screenshot::png(&crate::screenshot::Rgb {
        width: w,
        height: h,
        data: rgb,
    });
    Some(crate::screenshot::image_item(&png))
}

fn styles(args: &Map<String, Value>) -> HashMap<String, Vec<String>> {
    args.get("styles")
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    let s = v.as_str().unwrap_or("").trim().to_ascii_lowercase();
                    (k.clone(), if s.is_empty() { vec![] } else { vec![s] })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The rows the rule takes, from the template read (columns, divisions using each template).
fn template_rows(process: &dyn Process, args: &Map<String, Value>) -> Result<Vec<TemplateIn>> {
    let read = template_get::get(process, None)?;
    let styles = styles(args);
    Ok(read["templates"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            let name = t["template"].as_str().unwrap_or("").to_string();
            TemplateIn {
                battalions: t["columns"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|c| c.as_array().cloned().unwrap_or_default())
                    .filter_map(|b| b.as_str().map(String::from))
                    .collect(),
                divisions: t["divisions_using_template"].as_u64().unwrap_or(0) as usize,
                style: styles.get(&name).cloned().unwrap_or_default(),
                // the symbol a template carries is not read yet: every template counts as
                // default, so the rule never overrides a human it cannot see (apply refuses)
                current: None,
                ours: false,
                name,
            }
        })
        .collect())
}

pub(super) fn map(process: &dyn Process, args: &Map<String, Value>) -> Result<Value> {
    let (content, _) = dirs(process)?;
    let icons = icons(&content);
    let units = units(&content);
    let rows = template_rows(process, args)?;
    let choices = legibility::choose(&rows, &units, &icons);
    let view = armies::armies(process)?;
    let army_names: Vec<String> = view["armies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["army"].as_str().map(String::from))
        .collect();
    let group_names: Vec<String> = view["army_groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["army_group"].as_str().map(String::from))
        .collect();
    let mut all = army_names.clone();
    all.extend(group_names.iter().cloned());
    let generic = legibility::generic_army_names(&all);
    let armies: Vec<Value> = view["armies"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            let name = a["army"].as_str().unwrap_or("");
            json!({"army": name, "army_group": a["army_group"], "divisions": a["divisions"],
                "generic_name": generic.iter().any(|g| g == name)})
        })
        .collect();
    let groups: Vec<Value> = group_names
        .iter()
        .map(|g| json!({"army_group": g, "generic_name": generic.contains(g)}))
        .collect();
    let by_name = choices.iter().filter(|c| c.how == "by_name").count();
    Ok(json!({
        "templates": choices.iter().map(|c| c.to_json(&icons)).collect::<Vec<_>>(),
        "templates_told_apart_by_name": by_name,
        "armies": armies,
        "army_groups": groups,
        "symbols_read": false,
        "note": "a template's current symbol is not read yet (every template is taken as default); symbols cannot be set yet (symbol_command_not_mapped); army names: hoi4_army_rename (the executor names an army_layout role's army after the role)"
    }))
}

pub(super) fn run(process: &dyn Process, args: &Map<String, Value>) -> Result<Value> {
    let op = args.get("op").and_then(Value::as_str).unwrap_or("");
    let (content, install) = dirs(process)?;
    match op {
        "icons" => {
            let icons = icons(&content);
            let refs: Vec<&Icon> = icons.iter().collect();
            let undescribed = icons.iter().filter(|i| i.shows.is_none()).count();
            let mut out = json!({"icons": icons.iter().map(Icon::to_json).collect::<Vec<_>>(),
                "meanings": legibility::meanings(), "undescribed": undescribed,
                "sheet_order": "10 per row, left to right, in the order of icons"});
            if let Some(img) = sheet(&content, &install, &refs) {
                out[crate::screenshot::IMAGES_KEY] = json!([img]);
            }
            Ok(out)
        }
        "find" => {
            let q = args.get("query").and_then(Value::as_str).unwrap_or("");
            if q.trim().is_empty() {
                return Err(Error::new("invalid_arguments", "find needs a query"));
            }
            let icons = icons(&content);
            let mut out = legibility::find(q, &icons);
            let ids: Vec<u64> = std::iter::once(&out["resolved"])
                .chain(out["candidates"].as_array().into_iter().flatten())
                .filter_map(|r| r["id"].as_u64())
                .collect();
            let picked: Vec<&Icon> = ids
                .iter()
                .filter_map(|n| icons.iter().find(|i| u64::from(i.index) == *n))
                .collect();
            if let Some(img) = sheet(&content, &install, &picked) {
                out[crate::screenshot::IMAGES_KEY] = json!([img]);
            }
            Ok(out)
        }
        "map" => map(process, args),
        "apply" => {
            let template = args
                .get("template")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::new("invalid_arguments", "apply needs a template"))?;
            let m = map(process, args)?;
            let row = m["templates"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|t| t["template"] == template)
                .cloned()
                .ok_or_else(|| {
                    Error::new(
                        "template_unknown",
                        format!("No own template named \"{template}\""),
                    )
                })?;
            let mut symbol = row["symbol"].clone();
            if let Some(n) = args.get("symbol").and_then(Value::as_u64) {
                let icons = icons(&content);
                let icon = icons
                    .iter()
                    .find(|i| u64::from(i.index) == n)
                    .ok_or_else(|| {
                        Error::new("symbol_unknown", format!("No template symbol {n}"))
                    })?;
                let unit_type = row["unit_type"].as_str().unwrap_or("");
                if icon.shows.is_some() && !legibility::request_fits(icon, unit_type) {
                    return Err(Error::new(
                        "symbol_wrong_type",
                        format!(
                            "Symbol {n} shows {} ({}); \"{template}\" is {unit_type}: a viewer would read it as another unit type",
                            icon.shows.clone().unwrap_or_default(),
                            icon.meaning.join(", ")
                        ),
                    ));
                }
                symbol = json!(n);
            }
            Err(Error::new(
                "symbol_command_not_mapped",
                format!(
                    "\"{template}\" would take symbol {symbol} ({}); the game's CSetDivisionTemplateSymbolCommand is not mapped in the in-process module yet and the designer's symbol picker has no mouse path: nothing was changed",
                    row["symbol_shows"].as_str().unwrap_or("")
                ),
            ))
        }
        _ => Err(Error::new(
            "invalid_arguments",
            "op is one of icons, find, map, apply, show",
        )),
    }
}
