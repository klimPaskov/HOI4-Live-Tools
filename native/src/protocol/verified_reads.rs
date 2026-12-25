//! Public observation sessions have a smaller contract than the development catalogue.
//! Keep the list and the dispatcher together. A successfully decoded field alone is
//! insufficient evidence to expose it on a second platform or game build.
use crate::error::{Error, Result};
use serde_json::{json, Value};

pub(super) fn available(os: &str, name: &str) -> bool {
    match name {
        "hoi4_session" | "hoi4_capabilities" => true,
        "hoi4_overview" | "hoi4_economy" | "hoi4_army" | "hoi4_research" => {
            matches!(os, "windows" | "linux")
        }
        "hoi4_factories" | "hoi4_focus_completed" | "hoi4_events" | "hoi4_flags" => os == "linux",
        _ => false,
    }
}

pub(super) fn catalogue(os: &str, mut value: Value) -> Value {
    if let Some(tools) = value["tools"].as_array_mut() {
        tools.retain(|t| t["name"].as_str().is_some_and(|n| available(os, n)));
        for tool in tools {
            let description = match tool["name"].as_str().unwrap_or("") {
                "hoi4_session" => "Mode of this read-only session. Test mode permits the listed mod checks. It does not enable input.",
                "hoi4_capabilities" => "Reader platform, game build and session availability. Use tools/list for the supported reads.",
                "hoi4_focus_completed" => "Current national focus ID and a page of completed focus IDs for the player.",
                "hoi4_army" if os == "linux" => "Own division count, division IDs and province locations.",
                "hoi4_army" => "Number of divisions in the player's army.",
                "hoi4_research" if os == "linux" => "Own research slots, active technology IDs and completed technologies by level.",
                "hoi4_research" => {
                    tool["inputSchema"]["properties"] = json!({});
                    "Number of research slots and, where verified, their current technologies."
                }
                "hoi4_factories" => "Factory levels in owned states. Other countries require test mode.",
                "hoi4_events" => "Open events with their text and options. Does not answer events.",
                "hoi4_economy" => "Own factory counts, political power, stability and war support.",
                "hoi4_overview" => "Player, clock, internal speed (0 through 4), pause and verified research and focus fields.",
                _ => continue,
            };
            tool["description"] = json!(description);
        }
    }
    value
}

pub(super) fn refusal(name: &str, os: &str) -> Error {
    Error::new(
        "capability_unavailable",
        format!(
            "{name} has no verified live read for HOI4 1.20.3.0 on {os}. No value was returned."
        ),
    )
}

fn keep(v: &mut Value, fields: &[&str]) {
    if let Some(object) = v.as_object_mut() {
        object.retain(|k, _| fields.contains(&k.as_str()));
    }
}

/// This runs after session visibility. Nothing here may add back another country's data.
pub(super) fn project(os: &str, name: &str, mut v: Value) -> Result<Value> {
    match name {
        "hoi4_overview" | "hoi4_research" => {
            let slots = if name == "hoi4_overview" {
                "research"
            } else {
                "slots"
            };
            let rows = v[slots].as_array_mut().ok_or_else(|| refusal(name, os))?;
            let count = rows.len();
            for slot in rows {
                keep(slot, &["slot", "researching"]);
            }
            v["research_slots"] = json!(count);
            if os == "windows" {
                v.as_object_mut().unwrap().remove(slots);
                v.as_object_mut().unwrap().remove("focus");
            }
            if name == "hoi4_research" && os == "linux" {
                keep(
                    &mut v,
                    &[
                        "source",
                        "build_id",
                        "freshness",
                        "owned",
                        "observation_paused_game",
                        "research_slots",
                        "slots",
                        "researched",
                        "researched_count",
                        "offset",
                        "next_offset",
                    ],
                );
                if let Some(rows) = v["researched"].as_array_mut() {
                    for row in rows {
                        keep(row, &["id", "level_raw"]);
                    }
                }
                return Ok(v);
            }
            keep(
                &mut v,
                &[
                    "player",
                    "country",
                    "date",
                    "speed",
                    "paused",
                    "focus",
                    "research_slots",
                    slots,
                    "source",
                    "build_id",
                    "freshness",
                    "owned",
                    "observation_paused_game",
                    "session_mode",
                    "default_mode",
                ],
            );
        }
        "hoi4_army" => {
            if os == "linux" {
                if let Some(rows) = v["divisions"].as_array_mut() {
                    for row in rows {
                        keep(row, &["id", "location"]);
                        if let Some(location) = row.get_mut("location") {
                            keep(location, &["available", "province_id"]);
                        }
                    }
                }
            } else {
                v.as_object_mut().unwrap().remove("divisions");
            }
            keep(
                &mut v,
                &[
                    "player",
                    "date",
                    "count",
                    "divisions",
                    "source",
                    "build_id",
                    "freshness",
                    "owned",
                    "observation_paused_game",
                ],
            );
        }
        "hoi4_economy" => {
            keep(
                &mut v,
                &[
                    "player",
                    "date",
                    "factory_trigger_count",
                    "civilian_factories_available_for_projects",
                    "political_power",
                    "stability",
                    "war_support",
                    "source",
                    "build_id",
                    "freshness",
                    "owned",
                    "observation_paused_game",
                ],
            );
        }
        "hoi4_factories" => {
            if let Some(rows) = v["countries"].as_array_mut() {
                for row in rows {
                    keep(row, &["tag", "owned"]);
                }
            }
        }
        "hoi4_focus_completed" => {
            keep(
                &mut v,
                &[
                    "source",
                    "build_id",
                    "date",
                    "active_key",
                    "completed",
                    "completed_count",
                    "offset",
                    "limit",
                    "next_offset",
                    "freshness",
                    "owned",
                    "observation_paused_game",
                ],
            );
        }
        "hoi4_flags" => {
            keep(
                &mut v,
                &[
                    "country",
                    "global",
                    "state",
                    "flag_count",
                    "variable_count",
                    "flags",
                    "variables",
                ],
            );
            v["source"] = json!("native");
        }
        "hoi4_events" => {
            keep(&mut v, &["events"]);
            if let Some(events) = v["events"].as_array_mut() {
                for event in events {
                    keep(event, &["event", "title", "description", "options"]);
                }
            }
            v["source"] = json!("native");
        }
        _ => {}
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_reads_are_specific_to_the_platform_and_the_field() {
        for os in ["linux", "windows"] {
            let list = catalogue(os, super::super::tools(None));
            let names: Vec<_> = list["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap())
                .collect();
            assert!(names.contains(&"hoi4_overview"));
            assert!(!names.contains(&"hoi4_focus_list"));
            assert!(!names.contains(&"hoi4_state_snapshot"));
            assert!(!names.contains(&"hoi4_orders"));
            assert!(names.iter().all(|n| available(os, n)));
            let army = project(
                os,
                "hoi4_army",
                json!({"count":1,"divisions":[{"experience":7}]}),
            )
            .unwrap();
            assert_eq!(army["count"], 1);
            assert!(!army.to_string().contains("experience"));
            assert_eq!(army.get("divisions").is_some(), os == "linux");
            let slots = project(
                os,
                "hoi4_research",
                json!({"slots":[{"slot":0,"researching":"x","progress_raw":99}]}),
            )
            .unwrap();
            assert_eq!(slots["research_slots"], 1);
            assert!(!slots.to_string().contains("progress_raw"));
        }
        let world = project(
            "linux",
            "hoi4_factories",
            json!({"countries":[{"tag":"ABC","owned":{"military":2},"game_count":{"military":3}}]}),
        )
        .unwrap();
        assert_eq!(
            world["countries"][0],
            json!({"tag":"ABC","owned":{"military":2}})
        );
        let event = project("linux", "hoi4_events",
            json!({"events":[{"event":"survey.1","title":"Survey","options":["File"],"answerable":true}],"peace_conference_open":true})).unwrap();
        assert_eq!(
            event,
            json!({"events":[{"event":"survey.1","title":"Survey","options":["File"]}],"source":"native"})
        );
        let focus = project(
            "linux",
            "hoi4_focus_completed",
            json!({"active_key":"focus_1","completed":["focus_0"],"membership_entries":4}),
        )
        .unwrap();
        assert_eq!(
            focus,
            json!({"active_key":"focus_1","completed":["focus_0"]})
        );
    }
}
