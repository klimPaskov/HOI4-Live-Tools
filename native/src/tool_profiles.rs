//! Tool profiles: which tools `tools/list` shows (the owner, 4 Dec 2026: testing is the main mode).
//!
//! A client without tool deferral loads every listed definition into the model's context before
//! its first call, and the full catalogue is about 230,000 characters. A profile shapes only the
//! LISTING: every tool still works when called by name in every profile, and the FAIR/META guard
//! and the testing-mode rules (session_mode.rs) are unchanged.
//!
//! - `testing` (the default in a testing session): the test tools, the reads a tester needs,
//!   screenshots, the interface inspection and `hoi4_session`.
//! - `campaign` (the default in a campaign session): every tool except the test tools and the
//!   low-level interface probes no recorded run has called.
//! - `full`: everything (the catalogue `--list-tools` prints and tools.schema.json records).
//!
//! The choice, first found wins: `hoi4_session {"profile": ...}` (for this server process), a
//! `profile` parameter on the `tools/list` request, the `HOI4_LIVE_TOOLS` environment variable,
//! then the session kind. `hoi4_session {"tools": true | "<domain>"}` lists what is not listed by
//! domain and `hoi4_session {"describe": ["hoi4_x"]}` returns definitions, so nothing is
//! unreachable. Portable: no OS-specific code.
use crate::session_mode::{Kind, MARKING_TOOLS};
use serde_json::{json, Value};
use std::sync::Mutex;

/// The environment setting that picks the profile (`testing`, `campaign` or `full`).
pub const ENV: &str = "HOI4_LIVE_TOOLS";

/// The testing profile. Names not built into this runtime are skipped, so a tool another branch
/// adds (hoi4_test, the plan runner) is listed once it lands.
pub const TESTING: &[&str] = &[
    "hoi4_session",
    "hoi4_capabilities",
    "hoi4_overview",
    "hoi4_country_status",
    "hoi4_economy",
    "hoi4_state_snapshot",
    "hoi4_console",
    "hoi4_eval_effect",
    "hoi4_fire_event",
    "hoi4_check_trigger",
    "hoi4_logs",
    "hoi4_screenshot",
    "hoi4_events",
    "hoi4_event_choose",
    "hoi4_time",
    "hoi4_wait_for",
    "hoi4_ui_inspect",
    "hoi4_test",
];

/// Tools only a tester needs: listed under testing, left out of campaign (still callable).
const TESTING_ONLY: &[&str] = &["hoi4_test"];

/// Low-level interface probes and diagnostics that no recorded run (testing or campaign, 202
/// call logs to 4 Dec 2026) has called: listed only under `full`.
pub const DIAGNOSTIC: &[&str] = &[
    "hoi4_construction_clear_selection",
    "hoi4_construction_controls",
    "hoi4_construction_find_open",
    "hoi4_construction_find_state",
    "hoi4_construction_find_view",
    "hoi4_construction_open",
    "hoi4_construction_panel_probe",
    "hoi4_construction_place",
    "hoi4_construction_select",
    "hoi4_construction_target",
    "hoi4_construction_ui_probe",
    "hoi4_focus_input_probe",
    "hoi4_focus_node_detail",
    "hoi4_focus_search_state",
    "hoi4_input_geometry",
    "hoi4_production_controls",
    "hoi4_research_category",
    "hoi4_research_folders",
    "hoi4_research_node_detail",
    "hoi4_research_nodes",
    "hoi4_research_slot_control",
    "hoi4_research_ui",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Testing,
    Campaign,
    Full,
}

impl Profile {
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "testing" | "test" => Some(Self::Testing),
            "campaign" => Some(Self::Campaign),
            "full" | "all" => Some(Self::Full),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Testing => "testing",
            Self::Campaign => "campaign",
            Self::Full => "full",
        }
    }
    /// Whether `tools/list` shows this tool under this profile.
    pub fn lists(self, tool: &str) -> bool {
        match self {
            Self::Full => true,
            Self::Testing => TESTING.contains(&tool),
            Self::Campaign => {
                !DIAGNOSTIC.contains(&tool)
                    && !MARKING_TOOLS.contains(&tool)
                    && !TESTING_ONLY.contains(&tool)
            }
        }
    }
}

static CHOSEN: Mutex<Option<Profile>> = Mutex::new(None);

/// `hoi4_session {"profile": ...}`: the listing for the rest of this server process.
pub fn choose(profile: Profile) {
    *CHOSEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(profile);
}

/// The active profile and what chose it.
pub fn active(kind: Kind) -> (Profile, &'static str) {
    if let Some(p) = *CHOSEN.lock().unwrap_or_else(|e| e.into_inner()) {
        return (p, "hoi4_session");
    }
    if let Some(p) = std::env::var(ENV).ok().as_deref().and_then(Profile::parse) {
        return (p, ENV);
    }
    match kind {
        Kind::Testing => (Profile::Testing, "session kind"),
        Kind::Campaign => (Profile::Campaign, "session kind"),
    }
}

fn name_of(tool: &Value) -> &str {
    tool.get("name").and_then(Value::as_str).unwrap_or("")
}

/// The `{"tools":[...]}` listing reduced to the profile.
pub fn filter(mut listing: Value, profile: Profile) -> Value {
    if let Some(list) = listing.get_mut("tools").and_then(Value::as_array_mut) {
        list.retain(|t| profile.lists(name_of(t)));
    }
    listing
}

/// The domain a tool belongs to, from its name.
pub fn domain(tool: &str) -> &'static str {
    let word = tool
        .trim_start_matches("hoi4_")
        .split('_')
        .next()
        .unwrap_or("");
    match word {
        "console" | "eval" | "fire" | "check" | "logs" | "screenshot" | "test" | "session" => {
            "testing"
        }
        "army" | "armies" | "division" | "template" | "front" | "commanders" | "general"
        | "officer" | "battles" | "encirclement" | "deploy" | "train" | "supply" | "paradrop" => {
            "army"
        }
        "air" => "air",
        "fleet" | "fleets" | "naval" | "navy" | "convoys" => "navy",
        "construction" | "railway" | "states" | "state" | "province" => "construction",
        "production" | "design" | "designs" | "industry" | "stockpile" | "resources" | "trade"
        | "auto" | "mio" | "mios" | "economy" => "economy",
        "research" | "technology" | "doctrine" | "doctrines" => "research",
        "focus" => "focus",
        "diplomacy" | "faction" | "war" | "wars" | "peace" | "occupation" | "politics"
        | "decision" | "decisions" => "diplomacy_politics",
        "agency" | "operation" | "operations" | "operative" | "intelligence" | "special" => {
            "intelligence_projects"
        }
        "plan" | "autopilot" | "daily" | "skill" | "fact" | "observe" | "wait" | "alerts" => {
            "plan_executor_watch"
        }
        "ui" | "input" | "map" | "time" | "save" | "events" | "event" | "weather" => {
            "game_interface"
        }
        _ => "reads_other",
    }
}

fn first_sentence(text: &str) -> String {
    let cut = text
        .find(". ")
        .map(|i| i + 1)
        .unwrap_or(text.len())
        .min(200);
    let mut end = cut;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// `hoi4_session {"tools": true | "<domain>"}`: what the active profile lists, and every other
/// tool by domain (names only; with a domain, each with its first sentence).
pub fn directory(all: &Value, profile: Profile, why: &str, only: Option<&str>) -> Value {
    let empty = Vec::new();
    let list = all.get("tools").and_then(Value::as_array).unwrap_or(&empty);
    let mut listed = Vec::new();
    let mut other = serde_json::Map::new();
    for tool in list {
        let name = name_of(tool);
        if profile.lists(name) {
            listed.push(json!(name));
            if only.is_none() {
                continue;
            }
        }
        let d = domain(name);
        if only.is_some_and(|o| o != d) {
            continue;
        }
        let entry = if only.is_some() {
            json!({"name": name, "purpose": first_sentence(tool.get("description").and_then(Value::as_str).unwrap_or(""))})
        } else {
            json!(name)
        };
        other
            .entry(d)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .unwrap()
            .push(entry);
    }
    json!({
        "profile": profile.name(),
        "chosen_by": why,
        "profiles": ["testing", "campaign", "full"],
        "listed": listed,
        "by_domain": other,
        "how": "Every tool works by name in every profile. {\"describe\":[\"hoi4_x\"]} returns definitions; {\"tools\":\"<domain>\"} lists a domain with purposes; {\"profile\":\"full\"} lists everything from the next tools/list (or set HOI4_LIVE_TOOLS).",
    })
}

/// `hoi4_session {"describe": [...]}`: the full definitions of the named tools.
pub fn describe(all: &Value, names: &[String]) -> Value {
    let empty = Vec::new();
    let list = all.get("tools").and_then(Value::as_array).unwrap_or(&empty);
    let found: Vec<Value> = names
        .iter()
        .filter_map(|n| list.iter().find(|t| name_of(t) == n).cloned())
        .collect();
    let unknown: Vec<&String> = names
        .iter()
        .filter(|n| !list.iter().any(|t| name_of(t) == n.as_str()))
        .collect();
    json!({"tools": found, "unknown": unknown})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_shape_the_listing() {
        assert!(Profile::Testing.lists("hoi4_console"));
        assert!(!Profile::Testing.lists("hoi4_army_move"));
        assert!(Profile::Campaign.lists("hoi4_army_move"));
        assert!(!Profile::Campaign.lists("hoi4_console"));
        assert!(!Profile::Campaign.lists("hoi4_research_ui"));
        assert!(Profile::Full.lists("hoi4_research_ui"));
        assert_eq!(Profile::parse(" Full "), Some(Profile::Full));
        assert_eq!(Profile::parse("nonsense"), None);
        let listing = json!({"tools":[{"name":"hoi4_console"},{"name":"hoi4_army_move"}]});
        let t = filter(listing.clone(), Profile::Testing);
        assert_eq!(t["tools"].as_array().unwrap().len(), 1);
        let d = directory(&listing, Profile::Testing, "test", None);
        assert_eq!(d["by_domain"]["army"], json!(["hoi4_army_move"]));
        let one = describe(&listing, &["hoi4_army_move".into(), "hoi4_nope".into()]);
        assert_eq!(one["tools"].as_array().unwrap().len(), 1);
        assert_eq!(one["unknown"], json!(["hoi4_nope"]));
    }
}
