//! `hoi4_defines`: the game's defines by name, as the running game loads them (the install's `common/defines/*.lua`
//! with the enabled mods layered over it, files in name order, a later assignment wins). A pure read of game files:
//! no memory, no input, no lease. Lanes read the rules a mod may change (the planning cap and its daily gain, supply
//! and combat constants) here instead of carrying numbers of their own.
use super::army_hq::{define_in, Def};
use crate::error::{Error, Result};
use crate::platform::Process;
use serde_json::{json, Map, Value};

pub(super) const TOOL: &str = "hoi4_defines";

pub(super) fn tool() -> Value {
    json!({"name": TOOL,
        "description": "Read-only, from the game's files (no memory, no input, no lease): the value of each named define as the running game loads it: the install's common/defines/*.lua with the enabled mods layered over it, files in name order, a later assignment wins (a mod's NDefines.NX.NAME = v included). names: 1 to 64 define names (e.g. PLANNING_MAX). Answer: values {name: number, or a list for a table define, or null when no file assigns it}, file {name: the file that set it}, content (the folder read).",
        "inputSchema": {"type": "object", "properties": {"names": {"type": "array", "minItems": 1, "maxItems": 64,
            "items": {"type": "string", "minLength": 1, "maxLength": 96}}}, "required": ["names"], "additionalProperties": false},
        "annotations": {"readOnlyHint": true}})
}

/// The defines files of a content folder in load order: (file name, text).
fn files(content: &std::path::Path) -> Vec<(String, String)> {
    let mut paths: Vec<std::path::PathBuf> = std::fs::read_dir(content.join("common/defines"))
        .map(|r| {
            r.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e == "lua"))
                .collect()
        })
        .unwrap_or_default();
    paths.sort();
    paths
        .iter()
        .filter_map(|p| {
            let text = crate::image::game_file(p)?;
            Some((p.file_name()?.to_string_lossy().into_owned(), text))
        })
        .collect()
}

/// (pure) each name's value from the files in load order (a later file's assignment wins) and the file that set it.
fn values(files: &[(String, String)], names: &[String]) -> Value {
    let mut vals = Map::new();
    let mut from = Map::new();
    for name in names {
        let found = files
            .iter()
            .rev()
            .find_map(|(f, t)| define_in(t, name).map(|d| (f, d)));
        let (v, f) = match found {
            Some((f, Def::Num(n))) => (json!(n), json!(f)),
            Some((f, Def::Table(t))) => (json!(t), json!(f)),
            None => (Value::Null, Value::Null),
        };
        vals.insert(name.clone(), v);
        from.insert(name.clone(), f);
    }
    json!({"values": vals, "file": from})
}

pub(super) fn call(process: &dyn Process, args: &Map<String, Value>) -> Result<Value> {
    for k in args.keys() {
        if k != "names" {
            return Err(Error::new(
                "invalid_arguments",
                format!("hoi4_defines takes names; not {k}"),
            ));
        }
    }
    let names: Vec<String> = args
        .get("names")
        .and_then(Value::as_array)
        .filter(|a| (1..=64).contains(&a.len()))
        .and_then(|a| {
            a.iter()
                .map(|v| v.as_str().filter(|s| valid_name(s)).map(str::to_string))
                .collect()
        })
        .ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "names: 1 to 64 define names (letters, digits, _)",
            )
        })?;
    let content = super::mgmt::game_dir(process)?;
    let mut out = values(&files(&content), &names);
    out["content"] = json!(content.to_string_lossy());
    Ok(out)
}

fn valid_name(s: &str) -> bool {
    (1..=96).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_define_is_read_as_the_game_loads_it_and_a_later_mod_file_wins() {
        let files = vec![
            ("00_defines.lua".to_string(), "NDefines = { NMilitary = {\n\tPLANNING_MAX = 0.3, -- cap\n\tPLANNING_GAIN = 0.02,\n\tTABLE_X = { 1.0, 0.5 },\n} }".to_string()),
            ("zz_mod.lua".to_string(), "NDefines.NMilitary.PLANNING_MAX = 0.5\n".to_string()),
        ];
        let v = values(
            &files,
            &[
                "PLANNING_MAX".into(),
                "PLANNING_GAIN".into(),
                "TABLE_X".into(),
                "NOT_THERE".into(),
            ],
        );
        assert_eq!(v["values"]["PLANNING_MAX"], json!(0.5));
        assert_eq!(v["file"]["PLANNING_MAX"], json!("zz_mod.lua"));
        assert_eq!(v["values"]["PLANNING_GAIN"], json!(0.02));
        assert_eq!(v["values"]["TABLE_X"], json!([1.0, 0.5]));
        assert_eq!(v["values"]["NOT_THERE"], Value::Null);
        assert!(valid_name("PLANNING_MAX") && !valid_name("a.b") && !valid_name(""));
    }
}
