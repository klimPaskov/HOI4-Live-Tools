//! The reviewed memory reads of this folder without an input adapter: what the Windows server and a Linux
//! session without a bound window can answer. Reading only; on macOS the controller serves the same tools.
use super::{allowed, armies, commanders, country_status, events, flags, mapdata, states, string};
use super::{research_extras, state_table, template_get, wars};
use crate::{
    error::{Error, Result},
    platform::Process,
};
use serde_json::{Map, Value};

const TOOLS: &[&str] = &[
    "hoi4_country_status",
    "hoi4_events",
    "hoi4_states",
    "hoi4_armies",
    "hoi4_template_get",
    "hoi4_commanders",
    "hoi4_research_extras",
    "hoi4_wars",
    flags::NAME,
];

/// The descriptors of the tools `call` answers, as the macOS catalogue has them.
pub(crate) fn tools() -> Vec<Value> {
    super::mac_tool_list()
        .into_iter()
        .filter(|t| t["name"].as_str().is_some_and(|n| TOOLS.contains(&n)))
        .chain([flags::tool()])
        .collect()
}

/// Whether `call` answers this tool.
pub(crate) fn serves(name: &str) -> bool {
    TOOLS.contains(&name)
}

pub(crate) fn call(process: &dyn Process, name: &str, args: &Value) -> Result<Value> {
    let args = args
        .as_object()
        .ok_or_else(|| Error::new("invalid_arguments", "Arguments must be an object"))?;
    answer(process, name, args)
}

fn answer(process: &dyn Process, name: &str, args: &Map<String, Value>) -> Result<Value> {
    let dir = || {
        let game = process
            .identity()
            .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?;
        mapdata::game_dir(&game.exe)
    };
    match name {
        "hoi4_country_status" => {
            allowed(args, &[])?;
            country_status::status(process)
        }
        "hoi4_events" => {
            allowed(args, &[])?;
            events::list(process)
        }
        "hoi4_states" => {
            allowed(
                args,
                &[
                    "query",
                    "ids",
                    "owned_only",
                    "min_free_slots",
                    "building",
                    "min_level",
                    "max_level",
                    "resource",
                    "sort",
                    "limit",
                    "offset",
                ],
            )?;
            let table = state_table::Query::from_args(args)?;
            let query = string(args, "query")?;
            if query.len() > 64 || query.chars().any(char::is_control) {
                return Err(Error::new("invalid_arguments", "Invalid state query"));
            }
            states::lookup(process, &dir()?, query, table.as_ref())
        }
        "hoi4_armies" => {
            allowed(args, &["threat"])?;
            let mut view = armies::armies_with(process, None)?;
            if args.get("threat").and_then(Value::as_bool) != Some(false) {
                if let Ok(dir) = dir() {
                    let _ = armies::add_threats(process, &dir, &mut view);
                }
            }
            Ok(view)
        }
        "hoi4_template_get" => {
            allowed(args, &["template"])?;
            let only = args
                .get("template")
                .map(|_| string(args, "template"))
                .transpose()?;
            template_get::get(process, only)
        }
        "hoi4_commanders" => {
            allowed(args, &[])?;
            commanders::list(process)
        }
        "hoi4_research_extras" => {
            allowed(args, &[])?;
            research_extras::research_extras(process)
        }
        "hoi4_wars" => {
            allowed(args, &["enemies", "max_states", "states"])?;
            wars::wars(process, &dir()?, args)
        }
        flags::NAME => flags::read(process, args),
        _ => Err(Error::new("capability_unavailable", "Not a read tool")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_read_has_a_descriptor_and_a_visibility_class() {
        let names: Vec<String> = tools()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect();
        assert_eq!(names.len(), TOOLS.len(), "{names:?}");
        for name in TOOLS {
            assert!(crate::visibility::class_of(name).is_some(), "{name}");
        }
    }
}
